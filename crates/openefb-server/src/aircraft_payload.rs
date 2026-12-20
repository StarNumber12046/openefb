//! The adapters of the payload of the aircraft.
//!
//! The original connector answers `POST /efbx/setpayload` with the adapter
//! that belongs to the route of the payload of the loaded aircraft. Four
//! routes write the load of the aircraft itself:
//!
//! - the TFDi MD-11 writes the register of the zero fuel weight of its
//!   electronic flight bag in pounds, reads it back and pulses the register
//!   that tells the aircraft that it may apply the load,
//! - the iniBuilds A350 sends the event `INIB.SET_ZFW` of the simulator with
//!   the amount of the zero fuel weight in kilograms,
//! - the BlueBird 757 writes the weight of the passengers and of the cargo
//!   into two local variables in pounds,
//! - the PMDG 737 writes the zero fuel weight into the page of the payload of
//!   its right CDU,
//! - the iniBuilds A380 divides the passengers over its seven passenger
//!   stations and the cargo over its three cargo stations,
//! - the iFly 737 MAX divides the passengers over its seven cabins and the
//!   cargo over its two holds,
//! - the Fenix aircraft books the seats of its cabin and fills its three
//!   holds through the GraphQL service of the simulator.
//!
//! The source is the decompiled `WebServer.cs` and `Program.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{json, Map, Value};

use crate::aircraft_ops::AircraftOps;
use crate::fuel_core::{
    apply_load_plan, capture_payload_load_plan, requested_passenger_kg, PayloadLoadPlan,
    PayloadOrder,
};
use crate::pmdg_cdu;
use crate::sim_state::round_to_even;
use crate::simdata::FuelingStatusStore;

/// The route of the payload of the TFDi MD-11.
pub(crate) const TFDI_MD11_PAYLOAD_ROUTE: &str = "tfdi_md11_zfw";

/// The route of the payload of the iniBuilds A350.
pub(crate) const INIBUILDS_A350_PAYLOAD_ROUTE: &str = "inibuilds_a350_setzfw";

/// The route of the payload of the BlueBird 757.
pub(crate) const BBS_757_PAYLOAD_ROUTE: &str = "bbs_757_lvars";

/// The route of the payload of the PMDG 737.
pub(crate) const PMDG_737_PAYLOAD_ROUTE: &str = "pmdg_737_cdu_zfw";

/// The route of the payload of the iniBuilds A380.
pub(crate) const INIBUILDS_A380_PAYLOAD_ROUTE: &str = "inibuilds_a380_stations";

/// The route of the payload of the iFly 737 MAX.
pub(crate) const IFLY_737MAX_PAYLOAD_ROUTE: &str = "ifly_737max_zfw";

/// The route of the payload of the Fenix aircraft.
pub(crate) const FENIX_GRAPHQL_PAYLOAD_ROUTE: &str = "fenix_graphql";

/// The number of pounds in one kilogram.
pub(crate) const POUNDS_PER_KILOGRAM: f64 = 2.204_622_621_85;

/// The number of kilograms in one pound.
const KILOGRAMS_PER_POUND: f64 = 0.453_592_37;

/// The register of the zero fuel weight of the electronic flight bag of the
/// TFDi MD-11.
///
/// The original writes the amount of the zero fuel weight of the aircraft
/// into this register and reads it back, before it pulses the register that
/// tells the aircraft that it may apply the load.
const TFDI_MD11_ZFW_REGISTER: &str = "L:MD11_EFB_PAYLOAD_ZFW";

/// The register that tells the TFDi MD-11 that it may apply the load.
const TFDI_MD11_READY_REGISTER: &str = "L:MD11_EFB_READ_READY";

/// The tolerance of the readback of the register of the TFDi MD-11, in
/// pounds.
const TFDI_MD11_READBACK_TOLERANCE_LB: f64 = 50.0;

/// The number of attempts to write the register of the TFDi MD-11.
const TFDI_MD11_READBACK_ATTEMPTS: usize = 3;

/// The tolerance of the zero fuel weight of the TFDi MD-11, in kilograms.
///
/// The original accepts fifty pounds, which are the tolerance of the
/// readback of the register.
const TFDI_MD11_TOLERANCE_KG: f64 = 22.679_618_5;

/// The event of the connector that the iniBuilds aircraft listens to.
///
/// The original keeps the events of the connector in an enumeration and the
/// event of the zero fuel weight of the iniBuilds aircraft is the thirty
/// third one.
const INIB_SET_ZFW_EVENT: u32 = 32;

/// The name of the event of the iniBuilds aircraft.
const INIB_SET_ZFW_NAME: &str = "INIB.SET_ZFW";

/// The group of the events of the PMDG aircraft.
///
/// The original sends the event of the zero fuel weight of the iniBuilds
/// aircraft in the group of the PMDG aircraft.
const PMDG_NG3_EVENT_GROUP: u32 = 1;

/// The tolerance of the zero fuel weight of the iniBuilds aircraft, in
/// kilograms.
const INI_TOLERANCE_KG: f64 = 1.0;

/// The local variable of the passengers of the BlueBird 757.
const BBS_757_PASSENGER_VARIABLE: &str = "L:BBS_EFBX_SET_PAX_WEIGHT_LBS";

/// The local variable of the cargo of the BlueBird 757.
const BBS_757_CARGO_VARIABLE: &str = "L:BBS_EFBX_SET_CARGO_WEIGHT_LBS";

/// The local variable that holds the zero fuel weight of the PMDG 737.
///
/// The original reads this variable in pounds.
const PMDG_737_ZFW_VARIABLE: &str = "L:ZFW_Lvar";

/// The tolerance of the zero fuel weight of the PMDG 737, in kilograms.
const PMDG_737_TOLERANCE_KG: f64 = 50.0;

/// The tolerance of the answer of the connector, in kilograms.
///
/// The original compares the zero fuel weight that the aircraft reports with
/// the target of the order with fifty kilograms, whichever adapter of the
/// absolute zero fuel weight answers.
const ANSWER_MATCH_TOLERANCE_KG: f64 = 50.0;

/// The time that the adapter waits for the zero fuel weight of the aircraft.
const ZFW_CONFIRM_TIMEOUT: Duration = Duration::from_secs(10);

/// The time that the adapter waits for the zero fuel weight of the PMDG 737.
const PMDG_ZFW_CONFIRM_TIMEOUT: Duration = Duration::from_secs(25);

/// The time that a reading of the zero fuel weight must hold.
///
/// The original waits for the reading to hold for a second, so that a
/// transient value of the simulator does not confirm the load.
const ZFW_STABLE_DURATION: Duration = Duration::from_secs(1);

/// The delay between two readings of the zero fuel weight.
const ZFW_POLL_INTERVAL: Duration = Duration::from_millis(200);

/// The delay between two attempts to write the register of the TFDi MD-11.
const TFDI_MD11_RETRY_DELAY: Duration = Duration::from_millis(150);

/// The delay before the original pulses the register of the TFDi MD-11.
const TFDI_MD11_READY_DELAY: Duration = Duration::from_millis(100);

/// The interval between two repetitions of the command of the iniBuilds
/// aircraft.
const INI_RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// The interval between two repetitions of the command of the PMDG 737.
const PMDG_RETRY_INTERVAL: Duration = Duration::from_secs(5);

/// The number of repetitions of the command of the PMDG 737.
///
/// The original writes the zero fuel weight into the CDU of the aircraft at
/// most three times, when the aircraft does not report the amount that it
/// commanded.
const PMDG_MAX_RETRIES: usize = 2;

/// The stations of the iniBuilds A380 that hold the passengers.
const A380_PASSENGER_STATIONS: [i64; 7] = [6, 7, 8, 9, 10, 11, 12];

/// The stations of the iniBuilds A380 that hold the cargo.
const A380_CARGO_STATIONS: [i64; 3] = [3, 4, 5];

/// The stations of the iniBuilds A380 that hold the passengers and the
/// cargo.
const A380_PAYLOAD_STATIONS: [i64; 10] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 12];

/// The number of passengers that the A380 may carry.
const A380_MAX_PASSENGERS: f64 = 484.0;

/// The weight of a passenger of the A380 in kilograms.
///
/// The original divides the flexible weight of the load by this weight and
/// by the share of the passengers.
const A380_PASSENGER_WEIGHT_KG: f64 = 79.378_67;

/// The share of the load of the A380 that the passengers carry.
const A380_PASSENGER_SHARE: f64 = 0.42;

/// The share of the load of the A380 that the cargo carries.
const A380_CARGO_SHARE: f64 = 0.58;

/// The tolerance of the zero fuel weight of the A380, in kilograms.
const A380_TOLERANCE_KG: f64 = 1.0;

/// The time that the adapter waits for the load of the aircraft to settle.
///
/// The original waits five seconds for a reading of the zero fuel weight
/// that holds for a second.
const STATION_SETTLE_TIMEOUT: Duration = Duration::from_secs(5);

/// The time that the adapter waits for the stations of the A380 to empty.
const A380_RESET_TIMEOUT: Duration = Duration::from_secs(15);

/// The interval between two attempts to empty the stations of the A380.
const A380_RESET_RETRY_INTERVAL: Duration = Duration::from_secs(3);

/// The tolerance of the weight of an empty station of the A380, in
/// kilograms.
const A380_EMPTY_TOLERANCE_KG: f64 = 0.1;

/// The capacities of the passenger stations of the iFly 737 MAX 8-200.
const IFLY_737MAX_PASSENGER_CAPACITIES: [i64; 7] = [13, 32, 38, 30, 26, 25, 25];

/// The capacities of the passenger stations of the iFly 737 MAX 8-200.
const IFLY_737MAX_8200_PASSENGER_CAPACITIES: [i64; 7] = [20, 30, 42, 30, 29, 22, 24];

/// The order in which the original fills the passenger stations of the
/// iFly 737 MAX.
const IFLY_737MAX_PASSENGER_PRIORITY: [usize; 7] = [2, 3, 1, 4, 5, 6, 0];

/// The order in which the original corrects the allocation of the passengers
/// of the iFly 737 MAX 8-200.
const IFLY_737MAX_8200_CORRECTION_ORDER: [usize; 7] = [0, 6, 5, 4, 3, 2, 1];

/// The weight of a passenger of the iFly 737 MAX, in kilograms.
const IFLY_737MAX_PASSENGER_WEIGHT_KG: f64 = 88.0;

/// The weight that the iFly 737 MAX shares between a passenger and the
/// cargo of the order.
///
/// The original divides the load of the order by this weight to know how
/// many passengers it may carry.
const IFLY_737MAX_ZFW_SPLIT_WEIGHT_KG: f64 = 108.0;

/// The share of the cargo of the iFly 737 MAX that the forward hold carries.
const IFLY_737MAX_FORWARD_CARGO_SHARE: f64 = 0.417_747_358_309_318;

/// The tolerance of the zero fuel weight of the iFly 737 MAX, in kilograms.
const IFLY_737MAX_TOLERANCE_KG: f64 = 1.0;

/// The share of the cargo of the Fenix aircraft that the forward hold
/// carries.
const FENIX_FORWARD_CARGO_SHARE: f64 = 0.423_728_813_559_322;

/// The share of the cargo of the Fenix aircraft that the aft hold carries.
const FENIX_AFT_CARGO_SHARE: f64 = 0.423_728_813_559_322;

/// The share of the cargo of the Fenix aircraft that the bulk hold carries.
const FENIX_BULK_CARGO_SHARE: f64 = 0.152_542_372_881_355_94;

/// The context of an order of the payload.
pub(crate) struct PayloadContext<'a> {
    /// The route of the payload of the aircraft.
    pub route: &'static str,
    /// The label of the route of the payload.
    pub label: &'a str,
    /// The way that the profile of the aircraft was matched.
    pub matched_by: &'a str,
    /// The mode of the order.
    pub input_mode: &'a str,
    /// The empty weight of the aircraft in kilograms.
    pub empty_weight_kg: f64,
    /// The payload that the order asks for, in kilograms.
    pub requested_payload_kg: f64,
    /// The stations of the aircraft that hold the passengers.
    pub passenger_station_indices: &'a [i64],
    /// The stations of the aircraft that hold the cargo.
    pub cargo_station_indices: &'a [i64],
    /// The folder of the loaded aircraft.
    pub aircraft_folder: Option<&'a str>,
}

/// The answer of an adapter of the payload.
#[derive(Debug, Clone)]
pub(crate) struct PayloadOutcome {
    /// The fields of the answer of the connector.
    pub fields: Map<String, Value>,
    /// The payload that the adapter applied, in kilograms.
    ///
    /// The original publishes the progress of the loading of the payload with
    /// the weight that the aircraft accepted.
    pub applied_payload_kg: f64,
    /// The state of the zero fuel weight.
    ///
    /// The original keeps the state of the zero fuel weight in a field that
    /// every order clears before it writes its own answer. The BlueBird 757
    /// applies the load itself and keeps no state of the zero fuel weight.
    pub zfw: Option<Value>,
}

/// The failure of an adapter of the payload.
#[derive(Debug, Clone)]
pub(crate) struct PayloadFailure {
    /// The status of the answer.
    pub status: StatusCode,
    /// The name of the error of the answer.
    pub error: &'static str,
    /// The detail of the answer.
    pub detail: String,
}

impl PayloadFailure {
    /// The failure of an operation that the original reports as an invalid
    /// operation.
    ///
    /// The original answers `409` with such a failure.
    fn invalid_operation(detail: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            error: "payload_set_failed",
            detail: detail.into(),
        }
    }

    /// The failure of an operation that the original reports as an error of
    /// the simulator.
    ///
    /// The original answers `500` with such a failure.
    fn failed(detail: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            error: "payload_set_failed",
            detail: detail.into(),
        }
    }

    /// The failure of an order that the port does not answer yet.
    fn unavailable(route: &str) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            error: "payload_set_failed",
            detail: format!("The payload adapter of the route '{route}' is not available yet."),
        }
    }
}

/// Applies the adapter of the payload of the route of the aircraft.
///
/// The original chooses the adapter with the route of the payload of the
/// loaded aircraft and refuses a route that it does not know.
pub(crate) async fn apply(
    ops: &Arc<dyn AircraftOps>,
    order: &PayloadOrder,
    context: &PayloadContext<'_>,
    manual_unit_is_kg: Option<bool>,
    status: &FuelingStatusStore,
    fenix: Option<&Arc<crate::fenix::FenixClient>>,
) -> Result<PayloadOutcome, PayloadFailure> {
    match context.route {
        TFDI_MD11_PAYLOAD_ROUTE => tfdi_md11_zfw(ops, order, context, status).await,
        INIBUILDS_A350_PAYLOAD_ROUTE => inibuilds_a350_setzfw(ops, order, context, status).await,
        BBS_757_PAYLOAD_ROUTE => bbs_757_lvars(ops, order, context).await,
        PMDG_737_PAYLOAD_ROUTE => {
            pmdg_737_cdu_zfw(ops, order, context, manual_unit_is_kg, status).await
        }
        INIBUILDS_A380_PAYLOAD_ROUTE => inibuilds_a380_stations(ops, order, context, status).await,
        IFLY_737MAX_PAYLOAD_ROUTE => ifly_737max_zfw(ops, order, context, status).await,
        FENIX_GRAPHQL_PAYLOAD_ROUTE => fenix_graphql(ops, order, context, fenix).await,
        other => Err(PayloadFailure::unavailable(other)),
    }
}

/// Writes the zero fuel weight of the TFDi MD-11.
///
/// The original writes the register of the zero fuel weight of the electronic
/// flight bag of the aircraft in pounds, reads it back and pulses the
/// register that tells the aircraft that it may apply the load. It then
/// waits for the aircraft to report the zero fuel weight that it asked for.
async fn tfdi_md11_zfw(
    ops: &Arc<dyn AircraftOps>,
    order: &PayloadOrder,
    context: &PayloadContext<'_>,
    status: &FuelingStatusStore,
) -> Result<PayloadOutcome, PayloadFailure> {
    let target_kg = absolute_target_kg(order, context)?;

    // The original reads the register back and refuses the write when the
    // aircraft does not report the amount within fifty pounds. It tries three
    // times.
    let requested_lb = target_kg * POUNDS_PER_KILOGRAM;
    let mut readback = None;
    // The original names the last reading of the register in the message of
    // its failure.
    let mut last_readback = f64::NAN;
    for attempt in 1..=TFDI_MD11_READBACK_ATTEMPTS {
        if let Err(error) = ops
            .set_local_variable(TFDI_MD11_ZFW_REGISTER, requested_lb)
            .await
        {
            return Err(PayloadFailure::failed(error));
        }
        match ops.read_local_variable(TFDI_MD11_ZFW_REGISTER).await {
            Ok(value) => {
                last_readback = value;
                if value.is_finite()
                    && (value - requested_lb).abs() <= TFDI_MD11_READBACK_TOLERANCE_LB
                {
                    readback = Some(value);
                    break;
                }
                tracing::warn!(
                    attempt,
                    value,
                    requested_lb,
                    "the register of the zero fuel weight of the TFDi MD-11 did not hold the amount that it asked for"
                );
            }
            Err(error) => {
                last_readback = f64::NAN;
                tracing::warn!(
                    attempt,
                    %error,
                    "the register of the zero fuel weight of the TFDi MD-11 did not answer"
                );
            }
        }
        if attempt < TFDI_MD11_READBACK_ATTEMPTS {
            tokio::time::sleep(TFDI_MD11_RETRY_DELAY).await;
        }
    }
    let Some(_readback) = readback else {
        return Err(PayloadFailure::invalid_operation(format!(
            "TFDi MD-11 targets could not be verified before applying: {TFDI_MD11_ZFW_REGISTER} target={requested_lb:.2} lb/readback={last_readback:.2} lb. READY was not sent."
        )));
    };

    // The original pulses the register of the electronic flight bag of the
    // aircraft from zero to one, so that the aircraft applies the load.
    if let Err(error) = ops.set_local_variable(TFDI_MD11_READY_REGISTER, 0.0).await {
        return Err(PayloadFailure::failed(error));
    }
    tokio::time::sleep(TFDI_MD11_READY_DELAY).await;
    if let Err(error) = ops.set_local_variable(TFDI_MD11_READY_REGISTER, 1.0).await {
        return Err(PayloadFailure::failed(error));
    }

    // The original does not repeat the command of the aircraft in the order
    // of the payload. It waits for the aircraft to report the zero fuel
    // weight and reports the load with an advisory when it does not arrive.
    publish_checking(status, target_kg, TFDI_MD11_TOLERANCE_KG);
    let observed = confirm_zfw(
        ops,
        target_kg,
        TFDI_MD11_TOLERANCE_KG,
        ZFW_CONFIRM_TIMEOUT,
        None,
        status,
    )
    .await;
    let matched =
        observed.is_some_and(|value| (value - target_kg).abs() <= ANSWER_MATCH_TOLERANCE_KG);
    let state = if matched {
        "matched"
    } else {
        "capacity_limited"
    };
    let detail = if matched {
        String::new()
    } else {
        match observed {
            Some(value) => format!(
                "TFDi EFB ZFW target {target_kg:.1} kg was not confirmed; actual {value:.1} kg. Check ZFW."
            ),
            None => format!(
                "TFDi EFB ZFW target {target_kg:.1} kg was not confirmed because fresh ZFW telemetry was unavailable. Check ZFW."
            ),
        }
    };

    let fields = json!({
        "aircraftTitle": ops.aircraft_title(),
        "route": context.route,
        "routeLabel": context.label,
        "matchedBy": context.matched_by,
        "inputMode": context.input_mode,
        "strategy": "tfdiMd11EfbZfwLvar",
        "transport": "SimConnect LVAR",
        "plannedZfwKg": target_kg,
        "appliedZfwKg": observed,
        "appliedPayloadKg": observed.map(|value| value - context.empty_weight_kg),
        "passengerCount": passenger_count(order),
        "cargoWeightKg": cargo_weight(order),
        "zfwMatched": matched,
        "zfwToleranceKg": TFDI_MD11_TOLERANCE_KG,
    });

    Ok(PayloadOutcome {
        fields: fields.as_object().cloned().unwrap_or_default(),
        applied_payload_kg: observed
            .map(|value| value - context.empty_weight_kg)
            .unwrap_or_default(),
        zfw: Some(zfw_status(
            state,
            target_kg,
            observed,
            TFDI_MD11_TOLERANCE_KG,
            None,
            &detail,
        )),
    })
}

/// Writes the zero fuel weight of the iniBuilds A350.
///
/// The original sends the event of the aircraft with the amount of the zero
/// fuel weight in kilograms and waits for the aircraft to report the amount
/// that it asked for. It repeats the command every five seconds, while it
/// waits.
async fn inibuilds_a350_setzfw(
    ops: &Arc<dyn AircraftOps>,
    order: &PayloadOrder,
    context: &PayloadContext<'_>,
    status: &FuelingStatusStore,
) -> Result<PayloadOutcome, PayloadFailure> {
    let target_kg = absolute_target_kg(order, context)?;

    // The original rounds the amount to the nearest even number and sends it
    // as the data of the event of the aircraft.
    let data = round_to_even(target_kg, 0);
    if !(0.0..=4_294_967_295.0).contains(&data) {
        return Err(PayloadFailure::invalid_operation(
            "The zero fuel weight of the iniBuilds aircraft is out of range.",
        ));
    }
    if let Err(error) = ops
        .send_sim_event(
            INIB_SET_ZFW_EVENT,
            INIB_SET_ZFW_NAME,
            data as u32,
            PMDG_NG3_EVENT_GROUP,
        )
        .await
    {
        return Err(PayloadFailure::failed(error));
    }

    publish_checking(status, target_kg, INI_TOLERANCE_KG);
    let observed = confirm_zfw(
        ops,
        target_kg,
        INI_TOLERANCE_KG,
        ZFW_CONFIRM_TIMEOUT,
        Some(INI_RETRY_INTERVAL),
        status,
    )
    .await;

    // The original completes the load with the amount that the aircraft
    // reported, or with the target when the aircraft reported nothing.
    let applied_zfw_kg = observed.unwrap_or(target_kg);
    let matched =
        observed.is_some_and(|value| (value - target_kg).abs() <= ANSWER_MATCH_TOLERANCE_KG);
    let state = if matched {
        "matched"
    } else {
        "capacity_limited"
    };
    let detail = if matched {
        String::new()
    } else {
        match observed {
            Some(value) => format!(
                "iniBuilds ZFW did not reach {target_kg:.1} kg within 10 seconds; actual ZFW is {value:.1} kg. Loading completed with an advisory."
            ),
            None => "The iniBuilds aircraft did not provide fresh ZFW readback within 10 seconds. Loading completed with an advisory.".to_owned(),
        }
    };

    let fields = json!({
        "aircraftTitle": ops.aircraft_title(),
        "route": context.route,
        "routeLabel": context.label,
        "matchedBy": context.matched_by,
        "inputMode": context.input_mode,
        "strategy": "iniA350SetZfw",
        "transport": "SimConnect event",
        "plannedZfwKg": target_kg,
        "appliedZfwKg": applied_zfw_kg,
        "appliedPayloadKg": applied_zfw_kg - context.empty_weight_kg,
        "passengerCount": passenger_count(order),
        "cargoWeightKg": cargo_weight(order),
        "zfwMatched": matched,
        "zfwToleranceKg": INI_TOLERANCE_KG,
    });

    Ok(PayloadOutcome {
        fields: fields.as_object().cloned().unwrap_or_default(),
        applied_payload_kg: applied_zfw_kg - context.empty_weight_kg,
        zfw: Some(zfw_status(
            state,
            target_kg,
            observed,
            INI_TOLERANCE_KG,
            None,
            &detail,
        )),
    })
}

/// Writes the weight of the passengers and of the cargo of the BlueBird 757.
///
/// The original writes the weight of the passengers and of the cargo into two
/// local variables of the aircraft, in pounds.
async fn bbs_757_lvars(
    ops: &Arc<dyn AircraftOps>,
    order: &PayloadOrder,
    context: &PayloadContext<'_>,
) -> Result<PayloadOutcome, PayloadFailure> {
    let has_split = order.passenger_weight_kg.is_some()
        || order.passenger_count.is_some()
        || order.cargo_weight_kg.is_some();
    if !has_split && context.requested_payload_kg > 0.0 {
        return Err(PayloadFailure {
            status: StatusCode::BAD_REQUEST,
            error: "bbs_payload_split_required",
            detail: "BlueBird 757 requires passenger/cargo values; a combined payload or ZFW alone does not identify their split.".to_owned(),
        });
    }

    let passenger_kg = requested_passenger_kg(order);
    let cargo_kg = order.cargo_weight_kg.unwrap_or_default();
    if let Err(error) = ops
        .set_local_variable(
            BBS_757_PASSENGER_VARIABLE,
            passenger_kg * POUNDS_PER_KILOGRAM,
        )
        .await
    {
        return Err(PayloadFailure::failed(error));
    }
    if let Err(error) = ops
        .set_local_variable(BBS_757_CARGO_VARIABLE, cargo_kg * POUNDS_PER_KILOGRAM)
        .await
    {
        return Err(PayloadFailure::failed(error));
    }

    let applied_payload_kg = passenger_kg + cargo_kg;
    let fields = json!({
        "aircraftTitle": ops.aircraft_title(),
        "route": context.route,
        "routeLabel": context.label,
        "matchedBy": context.matched_by,
        "inputMode": context.input_mode,
        "strategy": "bbs757PassengerCargoLvars",
        "transport": "SimConnect LVAR",
        "emptyWeightKg": round_to_even(context.empty_weight_kg, 1),
        "requestedPayloadKg": round_to_even(context.requested_payload_kg, 1),
        "appliedPayloadKg": round_to_even(applied_payload_kg, 1),
        "appliedZfwKg": round_to_even(context.empty_weight_kg + applied_payload_kg, 1),
        "passengerWeightKg": round_to_even(passenger_kg, 1),
        "cargoWeightKg": round_to_even(cargo_kg, 1),
        "passengerCount": passenger_count(order),
    });

    Ok(PayloadOutcome {
        fields: fields.as_object().cloned().unwrap_or_default(),
        applied_payload_kg,
        // The original does not keep a state of the zero fuel weight for the
        // BlueBird 757, because the aircraft applies the load itself.
        zfw: None,
    })
}

/// Writes the zero fuel weight of the PMDG 737 through its right CDU.
///
/// The original drives the right CDU of the aircraft to the page of the
/// payload and writes the zero fuel weight into it. It then reads the zero
/// fuel weight of the aircraft back and waits until it confirms the amount
/// that it commanded.
async fn pmdg_737_cdu_zfw(
    ops: &Arc<dyn AircraftOps>,
    order: &PayloadOrder,
    context: &PayloadContext<'_>,
    manual_unit_is_kg: Option<bool>,
    status: &FuelingStatusStore,
) -> Result<PayloadOutcome, PayloadFailure> {
    let target_kg = absolute_target_kg(order, context)?;

    let commanded_kg = pmdg_cdu::set_zfw_via_cdu(ops, target_kg, manual_unit_is_kg)
        .await
        .map_err(PayloadFailure::invalid_operation)?;
    // The original sets the tolerance of the plan to the difference between
    // the target and the amount that the CDU accepted, plus two kilograms.
    let tolerance_kg = (target_kg - commanded_kg).abs() + 2.0;

    publish_checking(status, target_kg, tolerance_kg);
    let reading = confirm_pmdg_zfw(ops, target_kg, commanded_kg, manual_unit_is_kg).await;
    let Some(applied_zfw_kg) = reading.observed else {
        // The original refuses the order when the aircraft does not confirm
        // the amount that the CDU received.
        let observed_text = reading
            .observed
            .map(|value| format!("{value}"))
            .unwrap_or_default();
        return Err(PayloadFailure::invalid_operation(format!(
            "PMDG L:ZFW_Lvar did not confirm the CDU target {commanded_kg:.1} kg (requested {target_kg:.1} kg; actual {observed_text}). {}",
            reading.last_error.unwrap_or_default()
        )));
    };
    let matched = (applied_zfw_kg - commanded_kg).abs() <= PMDG_737_TOLERANCE_KG;

    let fields = json!({
        "route": context.route,
        "routeLabel": context.label,
        "inputMode": context.input_mode,
        "strategy": "pmdg737CduFsActionsPayload",
        "plannedZfwKg": target_kg,
        "commandedZfwKg": commanded_kg,
        "appliedZfwKg": applied_zfw_kg,
        "appliedPayloadKg": applied_zfw_kg - context.empty_weight_kg,
        "zfwMatched": matched,
        "capacityLimited": false,
        "zfwToleranceKg": tolerance_kg,
    });

    Ok(PayloadOutcome {
        fields: fields.as_object().cloned().unwrap_or_default(),
        applied_payload_kg: applied_zfw_kg - context.empty_weight_kg,
        zfw: Some(zfw_status(
            if matched { "matched" } else { "failed" },
            target_kg,
            Some(applied_zfw_kg),
            tolerance_kg,
            Some(commanded_kg),
            "PMDG ZFW confirmed from the PMDG LVAR or fresh simulator WeightBalance fallback.",
        )),
    })
}

/// Writes the load of the iniBuilds A380 into its payload stations.
///
/// The original divides the passengers over the seven passenger stations of
/// the aircraft and the cargo over its three cargo stations. It waits for
/// the load of the aircraft to settle and corrects it once, when the
/// aircraft does not reach the target.
async fn inibuilds_a380_stations(
    ops: &Arc<dyn AircraftOps>,
    order: &PayloadOrder,
    context: &PayloadContext<'_>,
    status: &FuelingStatusStore,
) -> Result<PayloadOutcome, PayloadFailure> {
    let empty_weight_kg = context.empty_weight_kg;
    if !empty_weight_kg.is_finite() || empty_weight_kg <= 0.0 {
        return Err(PayloadFailure::invalid_operation(
            "Aircraft payload requires valid aircraft empty weight and target ZFW.",
        ));
    }

    let has_split = has_split_mode(order);
    let named = named_stations(ops);
    let stations = reported_stations(ops);

    // The original reads the stations of the aircraft before it derives the
    // zero fuel weight of the order or the number of the passengers, and
    // refuses an order when the aircraft does not report them.
    let fixed_stations_kg = if order.zfw_kg.is_none() || !has_split {
        let station_total_kg =
            weight_in_stations(&stations, &A380_PAYLOAD_STATIONS).ok_or_else(|| {
                PayloadFailure::invalid_operation(
                    "Fresh A380 station weights are required before loading payload.",
                )
            })?;
        Some(observed_zfw_kg(ops) - station_total_kg)
    } else {
        None
    };

    // The original derives the zero fuel weight of the order out of the
    // weight that the aircraft carries outside of its stations, when the
    // order does not name it.
    let target_zfw_kg = match order.zfw_kg {
        Some(value) => value,
        None => fixed_stations_kg.unwrap_or_default() + context.requested_payload_kg,
    };
    if !target_zfw_kg.is_finite() {
        return Err(PayloadFailure::invalid_operation(
            "Aircraft payload requires valid aircraft empty weight and target ZFW.",
        ));
    }

    // The original derives the number of the passengers and the weight of
    // the cargo from the load of the aircraft, when the order does not name
    // them.
    let (
        passenger_count,
        reported_passenger_count,
        mut passenger_weight_per_person_kg,
        mut cargo_kg,
    ) = if has_split {
        let count = match order.passenger_count {
            Some(value) => crate::fuel_core::round_away_from_zero(value),
            None => {
                if order.passenger_weight_kg.is_some_and(|value| value > 0.0) {
                    1.0
                } else {
                    0.0
                }
            }
        };
        // The original divides the weight of the passengers by their number,
        // when the order names their weight.
        let weight = match order.passenger_weight_kg {
            Some(value) if count > 0.0 => value / count,
            _ => order.passenger_weight_per_person_kg,
        };
        (
            count.max(0.0),
            // The original publishes the number of the passengers that the
            // order names, and nothing when the order names their weight.
            order
                .passenger_count
                .map(crate::fuel_core::round_away_from_zero),
            weight.max(0.0),
            order.cargo_weight_kg.unwrap_or_default().max(0.0),
        )
    } else {
        let flexible_kg = (target_zfw_kg - fixed_stations_kg.unwrap_or_default()).max(0.0);
        let count = (flexible_kg * A380_PASSENGER_SHARE / A380_PASSENGER_WEIGHT_KG)
            .ceil()
            .min(A380_MAX_PASSENGERS);
        (
            count,
            Some(count),
            order.passenger_weight_per_person_kg.max(0.0),
            flexible_kg * A380_CARGO_SHARE,
        )
    };

    // The original builds the plan of the stations before it writes the
    // load, so that it knows the weight that the aircraft carries outside
    // of the stations of the plan.
    let mut plan = capture_payload_load_plan(
        &named,
        passenger_count * passenger_weight_per_person_kg,
        cargo_kg,
        context.passenger_station_indices,
        context.cargo_station_indices,
    )
    .map_err(PayloadFailure::invalid_operation)?;
    // The original refuses the aircraft when its stations do not match the
    // stations that it expects.
    configure_a380_station_distribution(&mut plan, passenger_count)?;

    // The original matches the load of the aircraft with the target and
    // divides the difference between the passengers and the cargo.
    let loaded_kg =
        weight_in_stations(&stations, &plan_station_indices(&plan)).ok_or_else(|| {
            PayloadFailure::invalid_operation("Payload station readback is incomplete.")
        })?;
    let fixed_kg = empty_weight_kg + ops.payload_kg() - loaded_kg;
    let flexible_kg = target_zfw_kg - fixed_kg;

    let (state, observed, applied_zfw_kg, applied_payload_kg, detail) = if flexible_kg < 0.0 {
        // The original loads nothing when the target lies below the weight
        // that the aircraft already carries. It keeps the number of the
        // passengers and gives every one of them no weight.
        passenger_weight_per_person_kg = 0.0;
        cargo_kg = 0.0;
        plan.target_passenger_kg = 0.0;
        plan.target_cargo_kg = 0.0;
        plan.target_payload_kg = 0.0;
        configure_a380_station_distribution(&mut plan, passenger_count)?;
        write_load_plan(ops, &plan).await?;
        let actual = observed_zfw_kg(ops);
        (
            "minimum_limited",
            Some(actual),
            Some(actual),
            0.0,
            "Payload set to zero because the planned ZFW is below the aircraft's minimum feasible loading."
                .to_owned(),
        )
    } else {
        let (passenger_kg, split_cargo_kg) = reconcile_payload_split(
            passenger_count,
            passenger_weight_per_person_kg,
            cargo_kg,
            flexible_kg,
        );
        if passenger_count > 0.0 {
            passenger_weight_per_person_kg = passenger_kg / passenger_count;
        }
        cargo_kg = split_cargo_kg;
        plan.target_passenger_kg = passenger_kg;
        plan.target_cargo_kg = cargo_kg;
        plan.target_payload_kg = passenger_kg + cargo_kg;

        status.set_payload_zfw(zfw_status(
            "loading",
            target_zfw_kg,
            Some(empty_weight_kg + ops.payload_kg()),
            A380_TOLERANCE_KG,
            None,
            "",
        ));

        // The original writes the stations of the aircraft in one snapshot.
        configure_a380_station_distribution(&mut plan, passenger_count)?;
        write_load_plan(ops, &plan).await?;

        // The original waits for the load of the aircraft to settle and
        // corrects it once, when the aircraft does not reach the target.
        let mut attempt = 0_usize;
        let mut previous_observed: Option<f64> = None;
        let mut previous_correction = 0.0_f64;
        let (state, observed, applied_zfw_kg, detail) = loop {
            publish_checking(status, target_zfw_kg, A380_TOLERANCE_KG);
            let decision = match decide_payload_zfw(
                ops,
                target_zfw_kg,
                A380_TOLERANCE_KG,
                attempt,
                previous_observed,
                previous_correction,
            )
            .await
            {
                Ok(decision) => decision,
                Err(failure) => {
                    status.set_payload_zfw(zfw_status(
                        "failed",
                        target_zfw_kg,
                        None,
                        A380_TOLERANCE_KG,
                        None,
                        &failure.detail,
                    ));
                    return Err(failure);
                }
            };
            match decision {
                ZfwDecision::Matched { observed_kg } => {
                    break (
                        "matched",
                        Some(observed_kg),
                        Some(observed_kg),
                        String::new(),
                    );
                }
                ZfwDecision::CapacityLimited {
                    observed_kg,
                    difference_kg,
                } => {
                    break (
                        "capacity_limited",
                        Some(observed_kg),
                        Some(observed_kg),
                        format!(
                            "Aircraft ZFW remains {difference_kg:.1} kg from the requested target; loading completed at the simulator-achieved weight."
                        ),
                    );
                }
                ZfwDecision::Correct {
                    observed_kg,
                    difference_kg,
                } => {
                    // The original corrects the load of the aircraft with
                    // the difference between the target and the weight that
                    // it reported.
                    let corrected_kg =
                        passenger_count * passenger_weight_per_person_kg + cargo_kg + difference_kg;
                    if !corrected_kg.is_finite() || corrected_kg < 0.0 {
                        passenger_weight_per_person_kg = 0.0;
                        cargo_kg = 0.0;
                        plan.target_passenger_kg = 0.0;
                        plan.target_cargo_kg = 0.0;
                        plan.target_payload_kg = 0.0;
                        configure_a380_station_distribution(&mut plan, passenger_count)?;
                        write_load_plan(ops, &plan).await?;
                        break (
                            "minimum_limited",
                            Some(observed_kg),
                            None,
                            "Payload set to zero after the simulator reported a ZFW above the planned minimum."
                                .to_owned(),
                        );
                    }
                    let (corrected_passenger_kg, corrected_cargo_kg) = reconcile_payload_split(
                        passenger_count,
                        passenger_weight_per_person_kg,
                        cargo_kg,
                        corrected_kg,
                    );
                    if passenger_count > 0.0 {
                        passenger_weight_per_person_kg = corrected_passenger_kg / passenger_count;
                    }
                    cargo_kg = corrected_cargo_kg;
                    plan.target_passenger_kg = corrected_passenger_kg;
                    plan.target_cargo_kg = corrected_cargo_kg;
                    plan.target_payload_kg = corrected_kg;
                    configure_a380_station_distribution(&mut plan, passenger_count)?;
                    write_load_plan(ops, &plan).await?;
                    status.set_payload_zfw(zfw_status(
                        "correcting",
                        target_zfw_kg,
                        Some(observed_kg),
                        A380_TOLERANCE_KG,
                        None,
                        "",
                    ));
                    previous_observed = Some(observed_kg);
                    previous_correction = difference_kg;
                    attempt += 1;
                }
            }
        };
        (
            state,
            observed,
            applied_zfw_kg,
            plan.target_payload_kg,
            detail,
        )
    };

    let fields = json!({
        "route": context.route,
        "routeLabel": context.label,
        "inputMode": context.input_mode,
        "plannedZfwKg": target_zfw_kg,
        "appliedZfwKg": applied_zfw_kg,
        "appliedPayloadKg": applied_payload_kg,
        // The original publishes the number of the passengers that the order
        // names, and nothing when the order names their weight.
        "passengerCount": reported_passenger_count
            .map(passenger_count_value)
            .unwrap_or(Value::Null),
        "passengerWeightPerPersonKg": if reported_passenger_count.is_some() {
            Value::from(passenger_weight_per_person_kg)
        } else {
            Value::Null
        },
        "passengerWeightKg": passenger_count * passenger_weight_per_person_kg,
        "cargoWeightKg": cargo_kg,
        // The original always reports that the load of the A380 matched the
        // target, even when the aircraft did not reach it.
        "zfwMatched": true,
        "zfwToleranceKg": A380_TOLERANCE_KG,
    });

    Ok(PayloadOutcome {
        fields: fields.as_object().cloned().unwrap_or_default(),
        applied_payload_kg,
        zfw: Some(zfw_status(
            state,
            target_zfw_kg,
            observed,
            A380_TOLERANCE_KG,
            None,
            &detail,
        )),
    })
}

/// Empties the passenger and cargo stations of the iniBuilds A380.
///
/// The original writes zero into the stations three to twelve and waits
/// until the aircraft reports that they are empty. It repeats the write
/// every three seconds and gives up after fifteen seconds. It accepts the
/// stations of the aircraft when every one of them is within a tenth of a
/// kilogram of zero and when they stay empty for a second.
pub(crate) async fn empty_a380_payload_stations(
    ops: &Arc<dyn AircraftOps>,
) -> Result<(), PayloadFailure> {
    let empty_stations = (3..=12).map(|index| (index, 0.0)).collect::<Vec<_>>();
    let indices = empty_stations
        .iter()
        .map(|(index, _)| *index)
        .collect::<Vec<_>>();
    let started = std::time::Instant::now();
    let deadline = started + A380_RESET_TIMEOUT;
    let mut next_retry = started + A380_RESET_RETRY_INTERVAL;
    let mut empty_since: Option<std::time::Instant> = None;
    // The original writes the empty stations before it waits for them.
    write_station_weights(ops, &empty_stations).await?;
    loop {
        let stations = reported_stations(ops);
        let empty = indices.iter().all(|index| {
            stations
                .iter()
                .find(|(reported, _)| reported == index)
                .is_some_and(|(_, weight)| {
                    weight.is_finite() && weight.abs() <= A380_EMPTY_TOLERANCE_KG
                })
        });
        if empty {
            let since = empty_since.get_or_insert_with(std::time::Instant::now);
            if since.elapsed() >= ZFW_STABLE_DURATION {
                return Ok(());
            }
        } else {
            empty_since = None;
        }
        if std::time::Instant::now() >= deadline {
            return Err(PayloadFailure::invalid_operation(
                "A380 passenger/cargo stations did not confirm empty within 15 seconds.",
            ));
        }
        // The original repeats the write every three seconds, until the
        // aircraft confirms that its stations are empty.
        if std::time::Instant::now() >= next_retry {
            write_station_weights(ops, &empty_stations).await?;
            next_retry = std::time::Instant::now() + A380_RESET_RETRY_INTERVAL;
        }
        tokio::time::sleep(ZFW_POLL_INTERVAL).await;
    }
}

/// Writes the load of the iFly 737 MAX into its payload stations.
///
/// The original gives every passenger eighty-eight kilograms, divides them
/// over the seven cabins of the aircraft and splits the cargo between its
/// two holds. It writes the nine stations in one structure of the
/// simulator.
async fn ifly_737max_zfw(
    ops: &Arc<dyn AircraftOps>,
    order: &PayloadOrder,
    context: &PayloadContext<'_>,
    status: &FuelingStatusStore,
) -> Result<PayloadOutcome, PayloadFailure> {
    let empty_weight_kg = context.empty_weight_kg;
    if !empty_weight_kg.is_finite() || empty_weight_kg <= 0.0 {
        return Err(PayloadFailure::invalid_operation(
            "Aircraft payload requires valid aircraft empty weight and target ZFW.",
        ));
    }
    let (capacities, is_8200) = ifly_passenger_capacities(context.aircraft_folder);
    let capacity = capacities.iter().sum::<i64>() as f64;
    let requested_payload_kg = context.requested_payload_kg.max(0.0);

    // The original derives the number of the passengers and the weight of
    // the cargo from the load of the order, when the order names no split.
    let has_split = has_split_mode(order);
    let (passenger_count, mut cargo_kg) = if has_split {
        let count =
            crate::fuel_core::round_away_from_zero(order.passenger_count.unwrap_or_default())
                .clamp(0.0, capacity);
        let cargo = match order.zfw_kg {
            Some(_) => (requested_payload_kg - count * IFLY_737MAX_PASSENGER_WEIGHT_KG).max(0.0),
            None => order.cargo_weight_kg.unwrap_or_default().max(0.0),
        };
        (count, cargo)
    } else {
        // The original divides the load of the order by the weight that it
        // shares between a passenger and the cargo of the aircraft.
        let count = (requested_payload_kg / IFLY_737MAX_ZFW_SPLIT_WEIGHT_KG)
            .floor()
            .clamp(0.0, capacity);
        let cargo = (requested_payload_kg - count * IFLY_737MAX_PASSENGER_WEIGHT_KG).max(0.0);
        (count, cargo)
    };
    // The original gives every passenger of the iFly 737 MAX eighty-eight
    // kilograms.
    let passenger_weight_per_person_kg = IFLY_737MAX_PASSENGER_WEIGHT_KG;
    let target_zfw_kg = match order.zfw_kg {
        Some(value) => value,
        None => empty_weight_kg + passenger_count * passenger_weight_per_person_kg + cargo_kg,
    };
    if !target_zfw_kg.is_finite() {
        return Err(PayloadFailure::invalid_operation(
            "Aircraft payload requires valid aircraft empty weight and target ZFW.",
        ));
    }

    // The original builds the plan of the stations before it matches the
    // load with the target.
    let named = named_stations(ops);
    let stations = reported_stations(ops);
    let plan = capture_payload_load_plan(
        &named,
        passenger_count * passenger_weight_per_person_kg,
        cargo_kg,
        context.passenger_station_indices,
        context.cargo_station_indices,
    )
    .map_err(PayloadFailure::invalid_operation)?;
    let loaded_kg =
        weight_in_stations(&stations, &plan_station_indices(&plan)).ok_or_else(|| {
            PayloadFailure::invalid_operation("Payload station readback is incomplete.")
        })?;
    let fixed_kg = empty_weight_kg + ops.payload_kg() - loaded_kg;
    let flexible_kg = target_zfw_kg - fixed_kg;

    let (state, observed, applied_zfw_kg, applied_payload_kg, detail) = if flexible_kg < 0.0 {
        // The original keeps the passengers of the aircraft and empties its
        // cargo, when the target lies below the weight that the aircraft
        // already carries.
        cargo_kg = 0.0;
        write_station_weights(
            ops,
            &ifly_station_weights(passenger_count, cargo_kg, &capacities, is_8200)?,
        )
        .await?;
        let actual = observed_zfw_kg(ops);
        (
            "minimum_limited",
            Some(actual),
            Some(actual),
            passenger_count * passenger_weight_per_person_kg,
            "Payload set to zero because the planned ZFW is below the aircraft's minimum feasible loading."
                .to_owned(),
        )
    } else {
        // The original keeps the number of the passengers and gives every
        // passenger eighty-eight kilograms, when it matches the load with
        // the target. The cargo carries the rest of the load.
        let passenger_kg = passenger_count * passenger_weight_per_person_kg;
        cargo_kg = (flexible_kg - passenger_kg).max(0.0);

        status.set_payload_zfw(zfw_status(
            "loading",
            target_zfw_kg,
            Some(empty_weight_kg + ops.payload_kg()),
            IFLY_737MAX_TOLERANCE_KG,
            None,
            "",
        ));

        // The original writes the nine stations of the aircraft in one
        // structure of the simulator.
        write_station_weights(
            ops,
            &ifly_station_weights(passenger_count, cargo_kg, &capacities, is_8200)?,
        )
        .await?;

        // The original waits for the load of the aircraft to settle and
        // corrects it once, when the aircraft does not reach the target.
        let mut attempt = 0_usize;
        let mut previous_observed: Option<f64> = None;
        let mut previous_correction = 0.0_f64;
        let (state, observed, applied_zfw_kg, detail) = loop {
            publish_checking(status, target_zfw_kg, IFLY_737MAX_TOLERANCE_KG);
            let decision = match decide_payload_zfw(
                ops,
                target_zfw_kg,
                IFLY_737MAX_TOLERANCE_KG,
                attempt,
                previous_observed,
                previous_correction,
            )
            .await
            {
                Ok(decision) => decision,
                Err(failure) => {
                    status.set_payload_zfw(zfw_status(
                        "failed",
                        target_zfw_kg,
                        None,
                        IFLY_737MAX_TOLERANCE_KG,
                        None,
                        &failure.detail,
                    ));
                    return Err(failure);
                }
            };
            match decision {
                ZfwDecision::Matched { observed_kg } => {
                    break (
                        "matched",
                        Some(observed_kg),
                        Some(observed_kg),
                        String::new(),
                    );
                }
                ZfwDecision::CapacityLimited {
                    observed_kg,
                    difference_kg,
                } => {
                    break (
                        "capacity_limited",
                        Some(observed_kg),
                        Some(observed_kg),
                        format!(
                            "Aircraft ZFW remains {difference_kg:.1} kg from the requested target; loading completed at the simulator-achieved weight."
                        ),
                    );
                }
                ZfwDecision::Correct {
                    observed_kg,
                    difference_kg,
                } => {
                    // The original corrects the load of the aircraft with
                    // the difference between the target and the weight that
                    // it reported.
                    let passenger_kg = passenger_count * passenger_weight_per_person_kg;
                    let corrected_kg = passenger_kg + cargo_kg + difference_kg;
                    if !corrected_kg.is_finite() || corrected_kg < 0.0 {
                        cargo_kg = 0.0;
                        write_station_weights(
                            ops,
                            &ifly_station_weights(passenger_count, cargo_kg, &capacities, is_8200)?,
                        )
                        .await?;
                        break (
                            "minimum_limited",
                            Some(observed_kg),
                            None,
                            "Payload set to zero after the simulator reported a ZFW above the planned minimum."
                                .to_owned(),
                        );
                    }
                    cargo_kg = (corrected_kg - passenger_kg).max(0.0);
                    write_station_weights(
                        ops,
                        &ifly_station_weights(passenger_count, cargo_kg, &capacities, is_8200)?,
                    )
                    .await?;
                    status.set_payload_zfw(zfw_status(
                        "correcting",
                        target_zfw_kg,
                        Some(observed_kg),
                        IFLY_737MAX_TOLERANCE_KG,
                        None,
                        "",
                    ));
                    previous_observed = Some(observed_kg);
                    previous_correction = difference_kg;
                    attempt += 1;
                }
            }
        };
        (
            state,
            observed,
            applied_zfw_kg,
            passenger_count * passenger_weight_per_person_kg + cargo_kg,
            detail,
        )
    };

    let fields = json!({
        "route": context.route,
        "routeLabel": context.label,
        "inputMode": context.input_mode,
        "plannedZfwKg": target_zfw_kg,
        "appliedZfwKg": applied_zfw_kg,
        "appliedPayloadKg": applied_payload_kg,
        "passengerCount": passenger_count_value(passenger_count),
        "passengerWeightPerPersonKg": passenger_weight_per_person_kg,
        "passengerWeightKg": passenger_count * passenger_weight_per_person_kg,
        "cargoWeightKg": cargo_kg,
        // The original always reports that the load of the iFly 737 MAX
        // matched the target, even when the aircraft did not reach it.
        "zfwMatched": true,
        "zfwToleranceKg": IFLY_737MAX_TOLERANCE_KG,
    });

    Ok(PayloadOutcome {
        fields: fields.as_object().cloned().unwrap_or_default(),
        applied_payload_kg,
        zfw: Some(zfw_status(
            state,
            target_zfw_kg,
            observed,
            IFLY_737MAX_TOLERANCE_KG,
            None,
            &detail,
        )),
    })
}

/// Writes the load of the Fenix aircraft through its GraphQL service.
///
/// The original books the seats of the cabin and fills the three holds of
/// the aircraft through the service that the simulator of the Fenix
/// aircraft runs.
async fn fenix_graphql(
    ops: &Arc<dyn AircraftOps>,
    order: &PayloadOrder,
    context: &PayloadContext<'_>,
    fenix: Option<&Arc<crate::fenix::FenixClient>>,
) -> Result<PayloadOutcome, PayloadFailure> {
    let Some(client) = fenix else {
        return Err(PayloadFailure {
            status: StatusCode::SERVICE_UNAVAILABLE,
            error: "fenix_graphql_unavailable",
            detail: "The Fenix service on localhost:8083 could not be reached.".to_owned(),
        });
    };

    // The original counts the passengers of the order, or derives them from
    // the weight of the passengers.
    let requested_passenger_count = match order.passenger_count {
        Some(value) => crate::fuel_core::round_away_from_zero(value).max(0.0) as i64,
        None => crate::fuel_core::round_away_from_zero(
            order.passenger_weight_kg.unwrap_or_default() / order.passenger_weight_per_person_kg,
        )
        .max(0.0) as i64,
    };
    let cargo_kg = order.cargo_weight_kg.unwrap_or_default().max(0.0);
    let passenger_weight_per_person_kg = order.passenger_weight_per_person_kg;

    let capacity = client
        .passenger_capacity_classified()
        .await
        .map_err(fenix_failure)?;
    let capacity = capacity.max(0) as usize;
    let applied_passenger_count = (requested_passenger_count.max(0) as usize).min(capacity);

    // The original keeps the seats that the electronic flight bag booked,
    // so that it does not move a passenger to another seat.
    let loading_order = if applied_passenger_count == 0 {
        Vec::new()
    } else {
        let layout = client.booked_seat_layout().await.map_err(fenix_failure)?;
        if !fenix_seat_layout_is_valid(&layout, capacity) {
            return Err(PayloadFailure::invalid_operation(
                "Fenix's booked-seat layout is unavailable or invalid. No replacement seating plan was generated.",
            ));
        }
        let booked_count = layout.iter().filter(|seat| seat.as_str() == "true").count();
        if applied_passenger_count > booked_count {
            return Err(PayloadFailure::invalid_operation(format!(
                "Fenix has {booked_count} booked seats but efbX requested {applied_passenger_count} occupants."
            )));
        }
        fenix_seat_loading_order(&layout, capacity, booked_count)?
    };

    let occupied_seats =
        build_fenix_occupied_seat_string(applied_passenger_count, capacity, &loading_order);
    let forward_cargo_kg = cargo_kg * FENIX_FORWARD_CARGO_SHARE;
    let aft_cargo_kg = cargo_kg * FENIX_AFT_CARGO_SHARE;
    let bulk_cargo_kg = cargo_kg * FENIX_BULK_CARGO_SHARE;
    client
        .set_payload(
            &occupied_seats,
            forward_cargo_kg,
            aft_cargo_kg,
            bulk_cargo_kg,
        )
        .await
        .map_err(fenix_failure)?;

    let estimated_passenger_weight_kg =
        applied_passenger_count as f64 * passenger_weight_per_person_kg;
    let fields = json!({
        "aircraftTitle": ops.aircraft_title(),
        "route": context.route,
        "routeLabel": context.label,
        "matchedBy": context.matched_by,
        "strategy": "fenixGraphQlLoadedPayload",
        "inputMode": context.input_mode,
        "plannedZfwKg": order.zfw_kg.map(|value| round_to_even(value, 1)),
        "requestedPassengerCount": requested_passenger_count,
        "appliedPassengerCount": applied_passenger_count,
        "passengerCapacity": capacity,
        "passengerWeightPerPersonKg": round_to_even(passenger_weight_per_person_kg, 1),
        "estimatedPassengerWeightKg": round_to_even(estimated_passenger_weight_kg, 1),
        "cargoWeightKg": round_to_even(cargo_kg, 1),
        "forwardCargoKg": round_to_even(forward_cargo_kg, 1),
        "aftCargoKg": round_to_even(aft_cargo_kg, 1),
        "bulkCargoKg": round_to_even(bulk_cargo_kg, 1),
        "estimatedPayloadKg": round_to_even(estimated_passenger_weight_kg + cargo_kg, 1),
        "passengerCountClamped": requested_passenger_count != applied_passenger_count as i64,
    });

    Ok(PayloadOutcome {
        fields: fields.as_object().cloned().unwrap_or_default(),
        applied_payload_kg: estimated_passenger_weight_kg + cargo_kg,
        // The original does not keep a state of the zero fuel weight for
        // the Fenix aircraft, because the aircraft applies the load itself.
        zfw: None,
    })
}

/// Whether the order names a split of passengers and cargo.
fn has_split_mode(order: &PayloadOrder) -> bool {
    order.passenger_weight_kg.is_some()
        || order.passenger_count.is_some()
        || order.cargo_weight_kg.is_some()
}

/// The stations of the aircraft with their weight in kilograms.
fn reported_stations(ops: &Arc<dyn AircraftOps>) -> Vec<(i64, f64)> {
    ops.payload_stations()
        .into_iter()
        .filter(|station| station.index >= 1 && station.index <= 24)
        .map(|station| (station.index, station.weight_kg))
        .collect()
}

/// The stations of the aircraft with their name.
fn named_stations(ops: &Arc<dyn AircraftOps>) -> Vec<(i64, String)> {
    ops.payload_stations()
        .into_iter()
        .filter(|station| station.index >= 1 && station.index <= 24)
        .map(|station| (station.index, station.name))
        .collect()
}

/// The weight that the aircraft reports in the given stations.
fn weight_in_stations(stations: &[(i64, f64)], indices: &[i64]) -> Option<f64> {
    let mut total = 0.0;
    for index in indices {
        let weight = stations
            .iter()
            .find(|(candidate, _)| candidate == index)
            .map(|(_, weight)| *weight)?;
        total += weight;
    }
    Some(total)
}

/// The stations of the plan.
fn plan_station_indices(plan: &PayloadLoadPlan) -> Vec<i64> {
    plan.passenger_stations
        .iter()
        .chain(plan.cargo_stations.iter())
        .map(|station| station.index)
        .collect()
}

/// Divides a weight between the passengers and the cargo.
///
/// The original keeps the share of the passengers and of the cargo of the
/// order when it matches the load of the aircraft with a target.
fn reconcile_payload_split(
    passenger_count: f64,
    passenger_weight_per_person_kg: f64,
    cargo_kg: f64,
    target_payload_kg: f64,
) -> (f64, f64) {
    if !target_payload_kg.is_finite() || target_payload_kg <= 0.0 {
        return (0.0, 0.0);
    }
    let requested_passenger_kg = if passenger_count > 0.0 {
        (passenger_count * passenger_weight_per_person_kg).max(0.0)
    } else {
        0.0
    };
    let requested_cargo_kg = cargo_kg.max(0.0);
    let requested_total_kg = requested_passenger_kg + requested_cargo_kg;
    if requested_total_kg > 0.0 {
        let passenger_kg = if passenger_count > 0.0 {
            target_payload_kg * requested_passenger_kg / requested_total_kg
        } else {
            0.0
        };
        return (passenger_kg, (target_payload_kg - passenger_kg).max(0.0));
    }
    if passenger_count > 0.0 {
        return (target_payload_kg, 0.0);
    }
    (0.0, target_payload_kg)
}

/// Divides the passengers and the cargo of the A380 over its stations.
///
/// The original gives the business class, the premium class and the economy
/// class a share that depends on the number of the passengers, and the
/// cargo a fixed share.
fn configure_a380_station_distribution(
    plan: &mut PayloadLoadPlan,
    passenger_count: f64,
) -> Result<(), PayloadFailure> {
    let mut passenger_indices = plan
        .passenger_stations
        .iter()
        .map(|station| station.index)
        .collect::<Vec<_>>();
    passenger_indices.sort_unstable();
    let mut cargo_indices = plan
        .cargo_stations
        .iter()
        .map(|station| station.index)
        .collect::<Vec<_>>();
    cargo_indices.sort_unstable();
    if passenger_indices != A380_PASSENGER_STATIONS || cargo_indices != A380_CARGO_STATIONS {
        return Err(PayloadFailure::invalid_operation(
            "The A380 did not report its expected passenger/cargo stations (3–12).",
        ));
    }

    let business = 0.185 * a380_scale(passenger_count, 250.0, 0.35);
    let premium = 0.115 * a380_scale(passenger_count, 200.0, 0.5);
    let economy = 1.0 - business - premium;
    let ratios = [
        (6, business * 0.028 / 0.185),
        (7, business * 0.12 / 0.185),
        (8, business * 0.037 / 0.185),
        (9, premium),
        (10, economy * 0.273 / 0.7),
        (11, economy * 0.257 / 0.7),
        (12, economy * 0.17 / 0.7),
        (3, 0.58),
        (4, 0.4),
        (5, 0.02),
    ];
    for station in plan
        .passenger_stations
        .iter_mut()
        .chain(plan.cargo_stations.iter_mut())
    {
        if let Some((_, ratio)) = ratios.iter().find(|(index, _)| *index == station.index) {
            station.ratio = *ratio;
        }
    }
    Ok(())
}

/// Scales the share of a cabin of the A380 with the number of passengers.
fn a380_scale(count: f64, low_count: f64, low_multiplier: f64) -> f64 {
    low_multiplier
        + (1.0 - low_multiplier)
            * ((count - low_count) / (A380_MAX_PASSENGERS - low_count)).clamp(0.0, 1.0)
}

/// Writes the load of a plan into the stations of the aircraft.
async fn write_load_plan(
    ops: &Arc<dyn AircraftOps>,
    plan: &PayloadLoadPlan,
) -> Result<(), PayloadFailure> {
    let (passengers, cargo) = apply_load_plan(plan);
    write_station_weights(ops, &passengers).await?;
    write_station_weights(ops, &cargo).await
}

/// Writes weights into the stations of the aircraft.
async fn write_station_weights(
    ops: &Arc<dyn AircraftOps>,
    weights: &[(i64, f64)],
) -> Result<(), PayloadFailure> {
    for (index, weight) in weights {
        if !weight.is_finite() || *weight < 0.0 {
            return Err(PayloadFailure::failed(format!(
                "Payload station {index} has an invalid weight."
            )));
        }
        ops.set_payload_station_weight_kg(*index, *weight)
            .await
            .map_err(PayloadFailure::failed)?;
    }
    Ok(())
}

/// Waits for the load of the aircraft to settle.
///
/// The original waits for a reading of the zero fuel weight that holds for
/// a second and that the simulator reported after the load.
async fn wait_for_settled_zfw(
    ops: &Arc<dyn AircraftOps>,
    timeout: Duration,
) -> Result<f64, PayloadFailure> {
    let started = std::time::Instant::now();
    let deadline = started + timeout;
    let mut anchor = f64::NAN;
    let mut stable_since = std::time::Instant::now();
    loop {
        let value = observed_zfw_kg(ops);
        if value.is_finite() && value > 0.0 {
            if !anchor.is_finite() || (value - anchor).abs() > 0.5 {
                anchor = value;
                stable_since = std::time::Instant::now();
            } else if stable_since.elapsed() >= ZFW_STABLE_DURATION
                && started.elapsed() >= Duration::from_secs(1)
            {
                return Ok(value);
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err(PayloadFailure::invalid_operation(
                "The simulator did not provide a fresh, settled ZFW readback; matching was stopped.",
            ));
        }
        tokio::time::sleep(ZFW_POLL_INTERVAL).await;
    }
}

/// The capacities of the passenger stations of the iFly 737 MAX.
///
/// The original reads a different set of capacities for the 8-200.
fn ifly_passenger_capacities(aircraft_folder: Option<&str>) -> ([i64; 7], bool) {
    let is_8200 = aircraft_folder
        .is_some_and(|folder| folder.trim().eq_ignore_ascii_case("ifly 737-max8200"));
    if is_8200 {
        (IFLY_737MAX_8200_PASSENGER_CAPACITIES, true)
    } else {
        (IFLY_737MAX_PASSENGER_CAPACITIES, false)
    }
}

/// Divides the passengers of the iFly 737 MAX over its cabins.
///
/// The original fills the cabin with the fewest passengers first and keeps
/// the order of the cabins of the aircraft. The 8-200 divides the
/// passengers over its cabins in proportion to their capacity and corrects
/// the remainder in the order of the cabins.
fn allocate_ifly_passengers(
    passenger_count: f64,
    capacities: &[i64; 7],
    is_8200: bool,
) -> Result<[i64; 7], PayloadFailure> {
    let total = capacities.iter().sum::<i64>().max(1);
    let count = (passenger_count.round().max(0.0) as i64).min(total);
    let mut counts = [0_i64; 7];
    if is_8200 {
        let mut residual = count;
        for (index, capacity) in capacities.iter().enumerate() {
            let share = (count as f64 * *capacity as f64 / total as f64).round() as i64;
            counts[index] = share;
            residual -= share;
        }
        while residual != 0 {
            let mut changed = false;
            for index in IFLY_737MAX_8200_CORRECTION_ORDER {
                if residual == 0 {
                    break;
                }
                if residual > 0 && counts[index] < capacities[index] {
                    counts[index] += 1;
                    residual -= 1;
                    changed = true;
                } else if residual < 0 && counts[index] > 0 {
                    counts[index] -= 1;
                    residual += 1;
                    changed = true;
                }
            }
            if !changed {
                // The original refuses the aircraft when it cannot divide
                // the passengers over its cabins.
                return Err(PayloadFailure::invalid_operation(
                    "iFly MAX 8-200 passenger allocation could not be reconciled.",
                ));
            }
        }
        return Ok(counts);
    }
    for _ in 0..count {
        let selected = IFLY_737MAX_PASSENGER_PRIORITY
            .iter()
            .copied()
            .filter(|index| counts[*index] < capacities[*index])
            .min_by(|left, right| {
                let left_ratio = (counts[*left] + 1) as f64 / capacities[*left] as f64;
                let right_ratio = (counts[*right] + 1) as f64 / capacities[*right] as f64;
                left_ratio
                    .partial_cmp(&right_ratio)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        IFLY_737MAX_PASSENGER_PRIORITY
                            .iter()
                            .position(|candidate| candidate == left)
                            .unwrap_or(0)
                            .cmp(
                                &IFLY_737MAX_PASSENGER_PRIORITY
                                    .iter()
                                    .position(|candidate| candidate == right)
                                    .unwrap_or(0),
                            )
                    })
            });
        let Some(selected) = selected else {
            break;
        };
        counts[selected] += 1;
    }
    Ok(counts)
}

/// The weights that the iFly 737 MAX carries in its nine stations.
///
/// The original gives every passenger eighty-eight kilograms and splits the
/// cargo between the forward hold and the aft hold.
fn ifly_station_weights(
    passenger_count: f64,
    cargo_kg: f64,
    capacities: &[i64; 7],
    is_8200: bool,
) -> Result<Vec<(i64, f64)>, PayloadFailure> {
    let counts = allocate_ifly_passengers(passenger_count, capacities, is_8200)?;
    let mut weights = Vec::with_capacity(9);
    for (index, count) in counts.iter().enumerate() {
        weights.push((
            (index + 1) as i64,
            *count as f64 * IFLY_737MAX_PASSENGER_WEIGHT_KG,
        ));
    }
    let cargo_kg = cargo_kg.max(0.0);
    let forward = cargo_kg * IFLY_737MAX_FORWARD_CARGO_SHARE;
    weights.push((8, forward));
    weights.push((9, cargo_kg - forward));
    Ok(weights)
}

/// The decision of the match of the load of the aircraft with a target.
///
/// The original waits for the load of the aircraft to settle and compares
/// it with the target. It corrects the load once and gives up when the
/// aircraft does not reach the target.
enum ZfwDecision {
    /// The load of the aircraft reached the target.
    Matched {
        /// The zero fuel weight that the aircraft reported.
        observed_kg: f64,
    },
    /// The load of the aircraft must be corrected.
    Correct {
        /// The zero fuel weight that the aircraft reported.
        observed_kg: f64,
        /// The difference between the target and the reported weight.
        difference_kg: f64,
    },
    /// The load of the aircraft cannot reach the target.
    CapacityLimited {
        /// The zero fuel weight that the aircraft reported.
        observed_kg: f64,
        /// The difference between the target and the reported weight.
        difference_kg: f64,
    },
}

/// Waits for the load of the aircraft and decides what the adapter does.
///
/// The original tries twice and gives up when the aircraft does not reach
/// the target or when the load of the aircraft does not change any more.
async fn decide_payload_zfw(
    ops: &Arc<dyn AircraftOps>,
    target_kg: f64,
    tolerance_kg: f64,
    attempt: usize,
    previous_observed: Option<f64>,
    previous_correction: f64,
) -> Result<ZfwDecision, PayloadFailure> {
    let settled = wait_for_settled_zfw(ops, STATION_SETTLE_TIMEOUT).await?;
    let difference_kg = target_kg - settled;
    if difference_kg.abs() <= tolerance_kg {
        return Ok(ZfwDecision::Matched {
            observed_kg: settled,
        });
    }
    let stalled = previous_observed
        .is_some_and(|previous| (settled - previous).abs() < previous_correction.abs() * 0.1);
    if attempt >= 1 || stalled {
        return Ok(ZfwDecision::CapacityLimited {
            observed_kg: settled,
            difference_kg,
        });
    }
    Ok(ZfwDecision::Correct {
        observed_kg: settled,
        difference_kg,
    })
}

/// Whether the layout of the seats of the Fenix aircraft is valid.
///
/// The original accepts a layout with one entry for every seat and a layout
/// of one hundred and eighty entries.
fn fenix_seat_layout_is_valid(layout: &[String], capacity: usize) -> bool {
    (layout.len() == capacity || layout.len() == 180)
        && layout
            .iter()
            .all(|seat| seat.as_str() == "true" || seat.as_str() == "false")
}

/// The order in which the Fenix aircraft fills the seats of its cabin.
///
/// The original fills the first booked seat and then the last booked seat,
/// so that the passengers spread over the cabin.
fn fenix_seat_loading_order(
    layout: &[String],
    capacity: usize,
    passenger_target: usize,
) -> Result<Vec<usize>, PayloadFailure> {
    if capacity == 0 || passenger_target > capacity {
        return Err(PayloadFailure::invalid_operation(
            "Fenix passenger target exceeds the available seat layout.",
        ));
    }
    if passenger_target == 0 {
        return Ok(Vec::new());
    }
    if !fenix_seat_layout_is_valid(layout, capacity) {
        return Err(PayloadFailure::invalid_operation(
            "Fenix booked-seat layout is unavailable or invalid. Boarding was not started to avoid reshuffling passengers.",
        ));
    }
    let booked = layout
        .iter()
        .take(capacity)
        .enumerate()
        .filter(|(_, seat)| seat.as_str() == "true")
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    if booked.len() != passenger_target {
        return Err(PayloadFailure::invalid_operation(format!(
            "Fenix has {} booked seats but efbX expects {passenger_target}. Reimport the SimBrief plan before boarding.",
            booked.len()
        )));
    }
    let mut order = Vec::with_capacity(booked.len());
    let mut front = 0_usize;
    let mut back = booked.len().saturating_sub(1);
    while front <= back {
        order.push(booked[front]);
        front += 1;
        if front <= back {
            order.push(booked[back]);
            back -= 1;
        }
    }
    Ok(order)
}

/// The seats of the cabin of the Fenix aircraft that the aircraft occupies.
///
/// The original writes one entry for every seat of the cabin.
fn build_fenix_occupied_seat_string(
    passenger_count: usize,
    capacity: usize,
    loading_order: &[usize],
) -> String {
    let mut seats = vec![false; capacity];
    let count = passenger_count.min(capacity).min(loading_order.len());
    for seat_index in loading_order.iter().take(count) {
        if *seat_index < capacity {
            seats[*seat_index] = true;
        }
    }
    seats
        .iter()
        .map(|occupied| if *occupied { "true" } else { "false" })
        .collect::<Vec<_>>()
        .join(",")
}

/// The failure of a request to the GraphQL service of the Fenix aircraft.
fn fenix_failure(failure: crate::fenix::FenixFailure) -> PayloadFailure {
    match failure {
        crate::fenix::FenixFailure::Unavailable(message) => PayloadFailure {
            status: StatusCode::SERVICE_UNAVAILABLE,
            error: "fenix_graphql_unavailable",
            detail: format!("The Fenix service on localhost:8083 could not be reached. {message}"),
        },
        crate::fenix::FenixFailure::Timeout(_) => PayloadFailure {
            status: StatusCode::GATEWAY_TIMEOUT,
            error: "fenix_graphql_timeout",
            detail: "The Fenix GraphQL request timed out.".to_owned(),
        },
        crate::fenix::FenixFailure::Rejected(message) => PayloadFailure {
            status: StatusCode::CONFLICT,
            error: "payload_set_failed",
            detail: message,
        },
    }
}

/// The number of the passengers of an order, as the original publishes it.
fn passenger_count_value(count: f64) -> Value {
    Value::from(count.round().max(0.0) as i64)
}

/// The zero fuel weight that the order asks for.
///
/// The original refuses a target that lies below the empty weight of the
/// aircraft and a target of an aircraft whose empty weight it does not know.
fn absolute_target_kg(
    order: &PayloadOrder,
    context: &PayloadContext<'_>,
) -> Result<f64, PayloadFailure> {
    let target_kg = order
        .zfw_kg
        .unwrap_or(context.empty_weight_kg + context.requested_payload_kg);
    if !context.empty_weight_kg.is_finite()
        || context.empty_weight_kg <= 0.0
        || !target_kg.is_finite()
        || target_kg < context.empty_weight_kg
    {
        return Err(PayloadFailure::invalid_operation(
            "Aircraft payload requires valid aircraft empty weight and target ZFW.",
        ));
    }
    Ok(target_kg)
}

/// Waits for the aircraft to report the zero fuel weight that it asked for.
///
/// The original reads the weight balance of the aircraft, waits for a reading
/// that holds for a second and repeats the command of the aircraft while it
/// waits, when the adapter of the aircraft asks for it.
async fn confirm_zfw(
    ops: &Arc<dyn AircraftOps>,
    target_kg: f64,
    tolerance_kg: f64,
    timeout: Duration,
    retry: Option<Duration>,
    status: &FuelingStatusStore,
) -> Option<f64> {
    let deadline = std::time::Instant::now() + timeout;
    let mut next_retry = std::time::Instant::now() + retry.unwrap_or(timeout);
    let mut matched_since: Option<std::time::Instant> = None;
    let mut observed: Option<f64> = None;
    loop {
        let value = observed_zfw_kg(ops);
        if value.is_finite() && value > 0.0 {
            observed = Some(value);
            if (value - target_kg).abs() <= tolerance_kg {
                let since = matched_since.get_or_insert_with(std::time::Instant::now);
                if since.elapsed() >= ZFW_STABLE_DURATION {
                    return Some(value);
                }
            } else {
                matched_since = None;
            }
        }

        if retry.is_some() && matched_since.is_none() && std::time::Instant::now() >= next_retry {
            // The original repeats the command of the aircraft every five
            // seconds, while it waits for the amount.
            let data = round_to_even(target_kg, 0);
            if let Err(error) = ops
                .send_sim_event(
                    INIB_SET_ZFW_EVENT,
                    INIB_SET_ZFW_NAME,
                    data as u32,
                    PMDG_NG3_EVENT_GROUP,
                )
                .await
            {
                tracing::warn!(%error, "the event of the zero fuel weight of the iniBuilds aircraft did not answer");
            }
            // The original publishes the state that tells that it corrects the
            // load of the aircraft.
            status.set_payload_zfw(zfw_status(
                "correcting",
                target_kg,
                observed,
                tolerance_kg,
                None,
                "",
            ));
            next_retry = std::time::Instant::now() + retry.unwrap_or(timeout);
        }

        if std::time::Instant::now() >= deadline {
            return observed;
        }
        tokio::time::sleep(ZFW_POLL_INTERVAL).await;
    }
}

/// Waits for the PMDG 737 to report the zero fuel weight that it commanded.
///
/// The original reads the local variable `L:ZFW_Lvar` of the aircraft, which
/// holds the amount in pounds, and waits for a reading that holds for a
/// second. It writes the amount into the CDU of the aircraft again when the
/// aircraft reports less than fifty kilograms below the amount that it
/// commanded.
async fn confirm_pmdg_zfw(
    ops: &Arc<dyn AircraftOps>,
    target_kg: f64,
    commanded_kg: f64,
    manual_unit_is_kg: Option<bool>,
) -> PmdgReading {
    let deadline = std::time::Instant::now() + PMDG_ZFW_CONFIRM_TIMEOUT;
    let mut next_retry = std::time::Instant::now() + PMDG_RETRY_INTERVAL;
    let mut matched_since: Option<std::time::Instant> = None;
    let mut observed: Option<f64> = None;
    let mut last_error: Option<String> = None;
    let mut retries = 0_usize;
    loop {
        match ops.read_local_variable(PMDG_737_ZFW_VARIABLE).await {
            Ok(pounds) => {
                let value = pounds * KILOGRAMS_PER_POUND;
                if value.is_finite() && value > 0.0 {
                    observed = Some(value);
                    last_error = None;
                    if (value - commanded_kg).abs() <= PMDG_737_TOLERANCE_KG {
                        let since = matched_since.get_or_insert_with(std::time::Instant::now);
                        if since.elapsed() >= ZFW_STABLE_DURATION {
                            return PmdgReading {
                                observed: Some(value),
                                last_error: None,
                            };
                        }
                    } else {
                        matched_since = None;
                    }
                }
            }
            Err(error) => {
                // The original names the message of the last failed reading in
                // the message of its failure.
                last_error = Some(error.clone());
                tracing::warn!(%error, "the zero fuel weight of the PMDG 737 did not answer");
            }
        }

        // The original writes the amount into the CDU of the aircraft again
        // when the aircraft reports less than fifty kilograms below the
        // amount that it commanded. It does it at most twice.
        if retries < PMDG_MAX_RETRIES
            && matched_since.is_none()
            && std::time::Instant::now() >= next_retry
            && observed.is_some_and(|value| {
                value < commanded_kg - PMDG_737_TOLERANCE_KG
                    && target_kg > value + PMDG_737_TOLERANCE_KG
            })
        {
            match pmdg_cdu::set_zfw_via_cdu(ops, target_kg, manual_unit_is_kg).await {
                Ok(_) => {
                    retries += 1;
                    matched_since = None;
                    next_retry = std::time::Instant::now() + PMDG_RETRY_INTERVAL;
                }
                Err(error) => {
                    tracing::warn!(%error, "the CDU of the PMDG 737 did not accept the zero fuel weight again");
                }
            }
        }

        if std::time::Instant::now() >= deadline {
            return PmdgReading {
                observed,
                last_error,
            };
        }
        tokio::time::sleep(ZFW_POLL_INTERVAL).await;
    }
}

/// The reading of the zero fuel weight of the PMDG 737.
#[derive(Debug, Clone)]
struct PmdgReading {
    /// The amount that the aircraft reported, in kilograms.
    observed: Option<f64>,
    /// The message of the last failed reading.
    last_error: Option<String>,
}

/// The zero fuel weight that the aircraft reports.
///
/// The original keeps the weight balance of the aircraft in a snapshot and
/// computes the zero fuel weight out of the gross weight and of the fuel on
/// board. The port adds the empty weight of the aircraft and the weight of
/// its payload stations, which is the same amount.
fn observed_zfw_kg(ops: &Arc<dyn AircraftOps>) -> f64 {
    ops.empty_weight_kg() + ops.payload_kg()
}

/// Publishes the state that tells that the adapter waits for the aircraft.
fn publish_checking(status: &FuelingStatusStore, target_kg: f64, tolerance_kg: f64) {
    status.set_payload_zfw(zfw_status(
        "checking",
        target_kg,
        None,
        tolerance_kg,
        None,
        "",
    ));
}

/// The state of the zero fuel weight.
///
/// The original publishes the state of the zero fuel weight of the aircraft
/// with these names.
fn zfw_status(
    state: &str,
    target_kg: f64,
    observed: Option<f64>,
    tolerance_kg: f64,
    commanded_kg: Option<f64>,
    detail: &str,
) -> Value {
    json!({
        "State": state,
        "Matched": state == "matched",
        "CapacityLimited": state == "capacity_limited",
        "MinimumLimited": state == "minimum_limited",
        "Completed": matches!(state, "matched" | "capacity_limited" | "minimum_limited"),
        "TargetKg": round_to_even(target_kg, 1),
        "ActualKg": observed.map(|value| round_to_even(value, 1)),
        "DifferenceKg": observed.map(|value| round_to_even(target_kg - value, 1)),
        "ToleranceKg": tolerance_kg,
        "CommandedKg": commanded_kg.map(|value| round_to_even(value, 1)),
        "Detail": detail,
    })
}

/// The number of the passengers of an order.
///
/// The original publishes the number of the passengers as an integer.
fn passenger_count(order: &PayloadOrder) -> Value {
    match order.passenger_count {
        Some(value) => Value::from(round_to_even(value, 0) as i64),
        None => Value::Null,
    }
}

/// The weight of the cargo of an order.
fn cargo_weight(order: &PayloadOrder) -> Value {
    match order.cargo_weight_kg {
        Some(value) => Value::from(round_to_even(value, 1)),
        None => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        absolute_target_kg, allocate_ifly_passengers, bbs_757_lvars,
        build_fenix_occupied_seat_string, configure_a380_station_distribution, confirm_zfw,
        fenix_seat_layout_is_valid, fenix_seat_loading_order, ifly_station_weights,
        reconcile_payload_split, tfdi_md11_zfw, zfw_status, PayloadContext, PayloadFailure,
        BBS_757_PAYLOAD_ROUTE, IFLY_737MAX_8200_PASSENGER_CAPACITIES,
        IFLY_737MAX_PASSENGER_CAPACITIES, IFLY_737MAX_PAYLOAD_ROUTE, INIBUILDS_A350_PAYLOAD_ROUTE,
        INIBUILDS_A380_PAYLOAD_ROUTE, POUNDS_PER_KILOGRAM, TFDI_MD11_PAYLOAD_ROUTE,
    };
    use crate::aircraft_ops::{AircraftFuture, AircraftOps, FuelTankStatus, PayloadStationInfo};
    use crate::fuel_core::{capture_payload_load_plan, PayloadOrder};
    use crate::simdata::FuelingStatusStore;
    use serde_json::Value;
    use std::sync::{Arc, Mutex};

    /// An aircraft that records the writes of the adapters.
    struct RecordingAircraft {
        variables: Mutex<Vec<(String, f64)>>,
        events: Mutex<Vec<(u32, String, u32, u32)>>,
        zfw_kg: Mutex<Option<f64>>,
        readback_offset: Mutex<f64>,
        stations: Mutex<Vec<(i64, String, f64)>>,
        station_writes: Mutex<Vec<(i64, f64)>>,
        tracks_stations: bool,
    }

    impl RecordingAircraft {
        fn new() -> Self {
            Self {
                variables: Mutex::new(Vec::new()),
                events: Mutex::new(Vec::new()),
                zfw_kg: Mutex::new(None),
                readback_offset: Mutex::new(0.0),
                stations: Mutex::new(Vec::new()),
                station_writes: Mutex::new(Vec::new()),
                tracks_stations: false,
            }
        }

        /// Gives the aircraft the stations that it reports.
        ///
        /// The original reads the stations of the aircraft out of the
        /// simulator. The fake aircraft keeps the weight that the adapter
        /// wrote into them, so that it reports the load that it carries.
        fn with_stations(mut self, stations: Vec<(i64, &str)>) -> Self {
            self.tracks_stations = true;
            let mut reported = self
                .stations
                .lock()
                .map(|stations| stations.clone())
                .unwrap_or_default();
            for (index, name) in stations {
                reported.push((index, name.to_owned(), 0.0));
            }
            if let Ok(mut current) = self.stations.lock() {
                *current = reported;
            }
            self
        }

        fn variables(&self) -> Vec<(String, f64)> {
            self.variables.lock().map(|v| v.clone()).unwrap_or_default()
        }

        fn events(&self) -> Vec<(u32, String, u32, u32)> {
            self.events.lock().map(|v| v.clone()).unwrap_or_default()
        }

        /// The weights that the adapter wrote into the stations.
        fn station_writes(&self) -> Vec<(i64, f64)> {
            self.station_writes
                .lock()
                .map(|writes| writes.clone())
                .unwrap_or_default()
        }
    }

    impl AircraftOps for RecordingAircraft {
        fn aircraft_title(&self) -> String {
            "Test Aircraft".to_owned()
        }

        fn connected(&self) -> bool {
            true
        }

        fn stationary(&self) -> bool {
            true
        }

        fn fuel_tanks(&self) -> Vec<FuelTankStatus> {
            Vec::new()
        }

        fn payload_stations(&self) -> Vec<PayloadStationInfo> {
            self.stations
                .lock()
                .map(|stations| {
                    stations
                        .iter()
                        .map(|(index, name, weight_kg)| PayloadStationInfo {
                            index: *index,
                            name: name.clone(),
                            weight_kg: *weight_kg,
                        })
                        .collect()
                })
                .unwrap_or_default()
        }

        fn empty_weight_kg(&self) -> f64 {
            40_000.0
        }

        fn payload_kg(&self) -> f64 {
            if self.tracks_stations {
                // The original reads the weight balance of the aircraft, so
                // the fake aircraft reports the load that it carries.
                return self
                    .stations
                    .lock()
                    .map(|stations| stations.iter().map(|(_, _, weight)| *weight).sum())
                    .unwrap_or_default();
            }
            self.zfw_kg
                .lock()
                .map(|z| z.unwrap_or(0.0) - 40_000.0)
                .unwrap_or(0.0)
        }

        fn set_fuel_tank_level_kg<'a>(
            &'a self,
            _tank: &'a str,
            _level_kg: f64,
        ) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn set_payload_station_weight_kg<'a>(
            &'a self,
            index: i64,
            weight_kg: f64,
        ) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async move {
                if let Ok(mut writes) = self.station_writes.lock() {
                    writes.push((index, weight_kg));
                }
                if self.tracks_stations {
                    if let Ok(mut stations) = self.stations.lock() {
                        if let Some(station) =
                            stations.iter_mut().find(|station| station.0 == index)
                        {
                            station.2 = weight_kg;
                        }
                    }
                }
                Ok(())
            })
        }

        fn set_local_variable<'a>(
            &'a self,
            name: &'a str,
            value: f64,
        ) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async move {
                if let Ok(mut variables) = self.variables.lock() {
                    variables.push((name.to_owned(), value));
                }
                Ok(())
            })
        }

        fn read_local_variable<'a>(
            &'a self,
            name: &'a str,
        ) -> AircraftFuture<'a, Result<f64, String>> {
            Box::pin(async move {
                let variables = self
                    .variables
                    .lock()
                    .map(|variables| variables.clone())
                    .unwrap_or_default();
                // The aircraft may answer with another amount than the one
                // that the adapter wrote, the way a simulator that did not
                // take the write answers.
                let offset = self
                    .readback_offset
                    .lock()
                    .map(|offset| *offset)
                    .unwrap_or_default();
                Ok(variables
                    .iter()
                    .rev()
                    .find(|(written, _)| written == name)
                    .map(|(_, value)| value + offset)
                    .unwrap_or(0.0))
            })
        }

        fn send_sim_event<'a>(
            &'a self,
            event_id: u32,
            name: &'a str,
            data: u32,
            group_id: u32,
        ) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async move {
                if let Ok(mut events) = self.events.lock() {
                    events.push((event_id, name.to_owned(), data, group_id));
                }
                Ok(())
            })
        }

        fn call_comm_bus_event<'a>(
            &'a self,
            _event_name: &'a str,
            _broadcast: openefb_simconnect::transport::CommBusBroadcast,
            _data: &'a [u8],
        ) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn set_door_state<'a>(
            &'a self,
            _route: &'a str,
            _control: &'a crate::aircraft_ops::DoorControl,
            _open: bool,
        ) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn release_external_equipment<'a>(
            &'a self,
            _equipment: &'a str,
        ) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn set_pmdg_gpu<'a>(&'a self, _connected: bool) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn set_ifly_gpu<'a>(&'a self, _connected: bool) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn read_pmdg_cdu_screen<'a>(
            &'a self,
        ) -> AircraftFuture<'a, Result<crate::pmdg_cdu::PmdgCduScreen, String>> {
            Box::pin(async { Err("the CDU is not available".to_owned()) })
        }

        fn press_pmdg_cdu_key<'a>(
            &'a self,
            _route: &'a str,
            _event_number: u32,
            _delay_ms: u64,
        ) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }

        fn read_pmdg_weight_unit<'a>(
            &'a self,
            _route: &'a str,
        ) -> AircraftFuture<'a, Result<Option<bool>, String>> {
            Box::pin(async { Ok(Some(true)) })
        }

        fn native_airport_parkings<'a>(
            &'a self,
            _icao: &'a str,
        ) -> AircraftFuture<'a, Result<Vec<crate::jetway::NativeParking>, String>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn native_jetways<'a>(
            &'a self,
            _airport_icao: &'a str,
            _parking_indices: &'a [i32],
        ) -> AircraftFuture<'a, Result<Vec<crate::jetway::NativeJetway>, String>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn toggle_native_jetway<'a>(&'a self) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn context(route: &'static str, requested_payload_kg: f64) -> PayloadContext<'static> {
        PayloadContext {
            route,
            label: "Test Aircraft",
            matched_by: "AircraftFolder",
            input_mode: "zfw",
            empty_weight_kg: 40_000.0,
            requested_payload_kg,
            passenger_station_indices: &[],
            cargo_station_indices: &[],
            aircraft_folder: None,
        }
    }

    fn order(zfw_kg: Option<f64>) -> PayloadOrder {
        PayloadOrder {
            zfw_kg,
            passenger_weight_per_person_kg: 80.0,
            ..PayloadOrder::default()
        }
    }

    #[test]
    fn refuses_a_target_that_lies_below_the_empty_weight() {
        let error = absolute_target_kg(
            &order(Some(10_000.0)),
            &context(TFDI_MD11_PAYLOAD_ROUTE, 0.0),
        )
        .expect_err("the target below the empty weight");
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert!(error.detail.contains("valid aircraft empty weight"));
    }

    #[tokio::test]
    async fn writes_the_register_of_the_tfdi_md11_and_pulses_the_ready_register() {
        let aircraft = Arc::new(RecordingAircraft::new());
        let ops: Arc<dyn AircraftOps> = aircraft.clone();
        // The aircraft reports the zero fuel weight that it was asked for.
        aircraft
            .zfw_kg
            .lock()
            .map(|mut z| *z = Some(50_000.0))
            .unwrap();
        let status = FuelingStatusStore::default();

        let outcome = tfdi_md11_zfw(
            &ops,
            &order(Some(50_000.0)),
            &context(TFDI_MD11_PAYLOAD_ROUTE, 0.0),
            &status,
        )
        .await
        .expect("the load of the aircraft");

        let variables = aircraft.variables();
        assert_eq!(
            variables[0],
            (
                "L:MD11_EFB_PAYLOAD_ZFW".to_owned(),
                50_000.0 * POUNDS_PER_KILOGRAM
            )
        );
        assert_eq!(variables[1], ("L:MD11_EFB_READ_READY".to_owned(), 0.0));
        assert_eq!(variables[2], ("L:MD11_EFB_READ_READY".to_owned(), 1.0));
        assert_eq!(outcome.fields["strategy"], "tfdiMd11EfbZfwLvar");
        assert_eq!(outcome.fields["zfwMatched"], true);
        assert_eq!(outcome.fields["appliedZfwKg"], 50_000.0);
        assert_eq!(outcome.fields["zfwToleranceKg"], 22.679_618_5);
        let zfw = outcome.zfw.expect("the state of the zero fuel weight");
        assert_eq!(zfw["State"], "matched");
        assert_eq!(zfw["ActualKg"], 50_000.0);
    }

    #[tokio::test]
    async fn refuses_the_load_of_the_tfdi_md11_when_the_register_does_not_hold_the_amount() {
        let aircraft = Arc::new(RecordingAircraft::new());
        let ops: Arc<dyn AircraftOps> = aircraft.clone();
        // The aircraft answers with an amount that lies more than fifty
        // pounds above the amount that the adapter wrote.
        aircraft
            .readback_offset
            .lock()
            .map(|mut offset| *offset = 100.0)
            .unwrap();
        let status = FuelingStatusStore::default();

        let error = tfdi_md11_zfw(
            &ops,
            &order(Some(50_000.0)),
            &context(TFDI_MD11_PAYLOAD_ROUTE, 0.0),
            &status,
        )
        .await
        .expect_err("the load of the aircraft");

        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert!(error.detail.starts_with(
            "TFDi MD-11 targets could not be verified before applying: L:MD11_EFB_PAYLOAD_ZFW target=110231.13 lb/readback=110331.13 lb. READY was not sent."
        ));
        // The original does not pulse the register that tells the aircraft
        // that it may apply the load.
        let variables = aircraft.variables();
        assert_eq!(variables.len(), 3);
        assert!(variables
            .iter()
            .all(|(name, _)| name == "L:MD11_EFB_PAYLOAD_ZFW"));
    }

    #[tokio::test]
    async fn writes_the_event_of_the_zero_fuel_weight_of_the_inibuilds_a350() {
        let aircraft = Arc::new(RecordingAircraft::new());
        let ops: Arc<dyn AircraftOps> = aircraft.clone();
        // The aircraft reports the zero fuel weight that it was asked for.
        aircraft
            .zfw_kg
            .lock()
            .map(|mut z| *z = Some(50_000.0))
            .unwrap();
        let status = FuelingStatusStore::default();

        let outcome = super::inibuilds_a350_setzfw(
            &ops,
            &order(Some(50_000.0)),
            &context(INIBUILDS_A350_PAYLOAD_ROUTE, 0.0),
            &status,
        )
        .await
        .expect("the load of the aircraft");

        // The original sends the event with the amount in kilograms, rounded
        // to the nearest even number, in the group of the PMDG aircraft.
        assert_eq!(
            aircraft.events(),
            vec![(32, "INIB.SET_ZFW".to_owned(), 50_000, 1)]
        );
        assert_eq!(outcome.fields["strategy"], "iniA350SetZfw");
        assert_eq!(outcome.fields["zfwMatched"], true);
        assert_eq!(outcome.fields["zfwToleranceKg"], 1.0);
    }

    #[tokio::test]
    async fn refuses_the_payload_of_the_bluebird_757_without_a_split() {
        let aircraft = Arc::new(RecordingAircraft::new());
        let ops: Arc<dyn AircraftOps> = aircraft.clone();
        let error = bbs_757_lvars(
            &ops,
            &order(Some(50_000.0)),
            &context(BBS_757_PAYLOAD_ROUTE, 10_000.0),
        )
        .await
        .expect_err("the order without a split");
        assert_eq!(error.status, axum::http::StatusCode::BAD_REQUEST);
        assert_eq!(error.error, "bbs_payload_split_required");
    }

    #[tokio::test]
    async fn writes_the_two_variables_of_the_bluebird_757_in_pounds() {
        let aircraft = Arc::new(RecordingAircraft::new());
        let ops: Arc<dyn AircraftOps> = aircraft.clone();
        let mut order = order(None);
        order.passenger_count = Some(10.0);
        order.cargo_weight_kg = Some(1_000.0);

        let outcome = bbs_757_lvars(&ops, &order, &context(BBS_757_PAYLOAD_ROUTE, 1_800.0))
            .await
            .expect("the load of the aircraft");

        let variables = aircraft.variables();
        assert_eq!(
            variables[0],
            (
                "L:BBS_EFBX_SET_PAX_WEIGHT_LBS".to_owned(),
                800.0 * POUNDS_PER_KILOGRAM
            )
        );
        assert_eq!(
            variables[1],
            (
                "L:BBS_EFBX_SET_CARGO_WEIGHT_LBS".to_owned(),
                1_000.0 * POUNDS_PER_KILOGRAM
            )
        );
        assert_eq!(outcome.fields["strategy"], "bbs757PassengerCargoLvars");
        assert_eq!(outcome.fields["appliedPayloadKg"], 1_800.0);
        assert!(outcome.zfw.is_none());
    }

    #[tokio::test]
    async fn waits_for_the_zero_fuel_weight_of_the_aircraft() {
        let aircraft = Arc::new(RecordingAircraft::new());
        let ops: Arc<dyn AircraftOps> = aircraft.clone();
        aircraft
            .zfw_kg
            .lock()
            .map(|mut z| *z = Some(50_000.0))
            .unwrap();
        let observed = confirm_zfw(
            &ops,
            50_000.0,
            1.0,
            std::time::Duration::from_secs(2),
            None,
            &FuelingStatusStore::default(),
        )
        .await
        .expect("the zero fuel weight of the aircraft");
        assert_eq!(observed, 50_000.0);
    }

    #[test]
    fn publishes_the_state_of_the_zero_fuel_weight() {
        let status = zfw_status("matched", 50_000.0, Some(49_999.5), 1.0, None, "");
        assert_eq!(status["State"], "matched");
        assert_eq!(status["Matched"], true);
        assert_eq!(status["Completed"], true);
        assert_eq!(status["ActualKg"], 49_999.5);
        assert_eq!(status["DifferenceKg"], 0.5);
        assert_eq!(status["CommandedKg"], Value::Null);
    }

    #[test]
    fn names_the_route_of_the_inibuilds_a350() {
        assert_eq!(INIBUILDS_A350_PAYLOAD_ROUTE, "inibuilds_a350_setzfw");
        let failure = PayloadFailure::invalid_operation("broken");
        assert_eq!(failure.error, "payload_set_failed");
    }

    /// The plan of the stations of the iniBuilds A380.
    fn a380_plan() -> crate::fuel_core::PayloadLoadPlan {
        let named = (3..=12)
            .map(|index| (index, format!("Station {index}")))
            .collect::<Vec<_>>();
        capture_payload_load_plan(
            &named,
            4_000.0,
            6_000.0,
            &[6, 7, 8, 9, 10, 11, 12],
            &[3, 4, 5],
        )
        .expect("the plan of the A380")
    }

    #[test]
    fn divides_the_load_of_the_a380_over_its_stations() {
        let mut plan = a380_plan();
        configure_a380_station_distribution(&mut plan, 100.0).expect("the distribution");
        let ratio = |index: i64| {
            plan.passenger_stations
                .iter()
                .chain(plan.cargo_stations.iter())
                .find(|station| station.index == index)
                .map(|station| station.ratio)
                .expect("the station of the A380")
        };

        // The original gives the business class the share of a cabin that
        // holds few passengers and grows it with the number of the
        // passengers. With a hundred passengers the share of the business
        // class keeps its lowest value.
        assert!((ratio(6) - 0.35 * 0.028).abs() < 1e-9);
        assert!((ratio(7) - 0.35 * 0.12).abs() < 1e-9);
        assert!((ratio(8) - 0.35 * 0.037).abs() < 1e-9);
        // The premium class keeps its lowest share too.
        assert!((ratio(9) - 0.5 * 0.115).abs() < 1e-9);
        // The economy class carries the rest of the passengers.
        let economy = 1.0 - 0.35 * 0.185 - 0.5 * 0.115;
        assert!((ratio(10) - economy * 0.273 / 0.7).abs() < 1e-9);
        assert!((ratio(11) - economy * 0.257 / 0.7).abs() < 1e-9);
        assert!((ratio(12) - economy * 0.17 / 0.7).abs() < 1e-9);
        // The cargo keeps a fixed share.
        assert!((ratio(3) - 0.58).abs() < 1e-9);
        assert!((ratio(4) - 0.4).abs() < 1e-9);
        assert!((ratio(5) - 0.02).abs() < 1e-9);
    }

    #[test]
    fn refuses_the_a380_when_its_stations_do_not_match() {
        let named = vec![(1, "Cabin".to_owned()), (2, "Hold".to_owned())];
        let mut plan =
            capture_payload_load_plan(&named, 1_000.0, 1_000.0, &[1], &[2]).expect("the plan");
        let error = configure_a380_station_distribution(&mut plan, 100.0)
            .expect_err("the stations of the A380");
        assert_eq!(
            error.detail,
            "The A380 did not report its expected passenger/cargo stations (3–12)."
        );
    }

    #[test]
    fn divides_the_passengers_of_the_ifly_737_max_over_its_cabins() {
        // The original fills the cabin with the fewest passengers first.
        let counts = allocate_ifly_passengers(1.0, &IFLY_737MAX_PASSENGER_CAPACITIES, false)
            .expect("the cabins");
        assert_eq!(counts, [0, 0, 1, 0, 0, 0, 0]);

        // The second passenger goes to the cabin that holds the fewest
        // passengers then.
        let counts = allocate_ifly_passengers(2.0, &IFLY_737MAX_PASSENGER_CAPACITIES, false)
            .expect("the cabins");
        assert_eq!(counts, [0, 1, 1, 0, 0, 0, 0]);

        // Every cabin keeps its share of the passengers.
        let counts = allocate_ifly_passengers(92.0, &IFLY_737MAX_PASSENGER_CAPACITIES, false)
            .expect("the cabins");
        assert_eq!(counts.iter().sum::<i64>(), 92);
        assert!(counts
            .iter()
            .zip(IFLY_737MAX_PASSENGER_CAPACITIES.iter())
            .all(|(count, capacity)| count <= capacity));
    }

    #[test]
    fn divides_the_passengers_of_the_ifly_737_max_8200_in_proportion() {
        // The original divides the passengers of the 8-200 in proportion to
        // the capacity of its cabins and corrects the remainder in the order
        // of the cabins.
        let counts = allocate_ifly_passengers(100.0, &IFLY_737MAX_8200_PASSENGER_CAPACITIES, true)
            .expect("the cabins");
        assert_eq!(counts, [11, 15, 21, 15, 15, 11, 12]);
    }

    #[test]
    fn writes_the_weights_of_the_ifly_737_max() {
        let weights = ifly_station_weights(2.0, 1_000.0, &IFLY_737MAX_PASSENGER_CAPACITIES, false)
            .expect("the stations of the iFly 737 MAX");
        assert_eq!(weights.len(), 9);
        // The original gives every passenger eighty-eight kilograms.
        assert_eq!(weights[1], (2, 88.0));
        assert_eq!(weights[2], (3, 88.0));
        // The cargo is split between the forward hold and the aft hold.
        assert!((weights[7].1 - 1_000.0 * 0.417_747_358_309_318).abs() < 1e-9);
        assert!((weights[8].1 - (1_000.0 - weights[7].1)).abs() < 1e-9);
    }

    #[test]
    fn divides_the_load_between_the_passengers_and_the_cargo() {
        // The original keeps the share of the passengers and of the cargo of
        // the order when it matches the load of the aircraft with a target.
        let (passengers, cargo) = reconcile_payload_split(10.0, 80.0, 1_000.0, 2_000.0);
        assert!((passengers - 2_000.0 * 800.0 / 1_800.0).abs() < 1e-9);
        assert!((cargo - (2_000.0 - passengers)).abs() < 1e-9);

        // An order that names no split loads the cargo.
        let (passengers, cargo) = reconcile_payload_split(0.0, 80.0, 0.0, 500.0);
        assert_eq!(passengers, 0.0);
        assert_eq!(cargo, 500.0);
    }

    #[test]
    fn accepts_the_layout_of_the_seats_of_the_fenix_aircraft() {
        let layout = vec!["false".to_owned(); 4];
        assert!(fenix_seat_layout_is_valid(&layout, 4));
        // The original accepts a layout of one hundred and eighty seats for
        // every aircraft of the family.
        assert!(fenix_seat_layout_is_valid(
            &vec!["false".to_owned(); 180],
            4
        ));
        assert!(!fenix_seat_layout_is_valid(&vec!["false".to_owned(); 5], 4));
        assert!(!fenix_seat_layout_is_valid(
            &[
                "true".to_owned(),
                "false".to_owned(),
                "false".to_owned(),
                "yes".to_owned()
            ],
            4
        ));
    }

    #[test]
    fn fills_the_seats_of_the_fenix_aircraft_from_the_front_and_from_the_back() {
        let layout = vec![
            "true".to_owned(),
            "false".to_owned(),
            "true".to_owned(),
            "false".to_owned(),
            "true".to_owned(),
        ];
        let order = fenix_seat_loading_order(&layout, 5, 3).expect("the order of the seats");
        assert_eq!(order, vec![0, 4, 2]);
        assert_eq!(
            build_fenix_occupied_seat_string(3, 5, &order),
            "true,false,true,false,true"
        );
    }

    #[test]
    fn refuses_the_fenix_aircraft_when_the_booked_seats_do_not_match() {
        let layout = vec!["true".to_owned(), "false".to_owned(), "true".to_owned()];
        let error = fenix_seat_loading_order(&layout, 3, 3).expect_err("the booked seats");
        assert_eq!(
            error.detail,
            "Fenix has 2 booked seats but efbX expects 3. Reimport the SimBrief plan before boarding."
        );
    }

    /// The context of an order that names the stations of its aircraft.
    fn station_context(
        route: &'static str,
        requested_payload_kg: f64,
        passenger_stations: &'static [i64],
        cargo_stations: &'static [i64],
    ) -> PayloadContext<'static> {
        PayloadContext {
            route,
            label: "Test Aircraft",
            matched_by: "AircraftFolder",
            input_mode: "zfw",
            empty_weight_kg: 40_000.0,
            requested_payload_kg,
            passenger_station_indices: passenger_stations,
            cargo_station_indices: cargo_stations,
            aircraft_folder: None,
        }
    }

    #[tokio::test]
    async fn writes_the_ten_stations_of_the_a380() {
        let aircraft = Arc::new(RecordingAircraft::new().with_stations(vec![
            (3, "Hold 1"),
            (4, "Hold 2"),
            (5, "Hold 3"),
            (6, "Cabin 1"),
            (7, "Cabin 2"),
            (8, "Cabin 3"),
            (9, "Cabin 4"),
            (10, "Cabin 5"),
            (11, "Cabin 6"),
            (12, "Cabin 7"),
        ]));
        let ops: Arc<dyn AircraftOps> = aircraft.clone();
        let status = FuelingStatusStore::default();
        let context = station_context(
            INIBUILDS_A380_PAYLOAD_ROUTE,
            10_000.0,
            &[6, 7, 8, 9, 10, 11, 12],
            &[3, 4, 5],
        );

        let outcome = super::inibuilds_a380_stations(&ops, &order(None), &context, &status)
            .await
            .expect("the load of the aircraft");

        // The original writes the load of the aircraft into its ten stations.
        let writes = aircraft.station_writes();
        assert_eq!(writes.len(), 10);
        let total = writes.iter().map(|(_, weight)| *weight).sum::<f64>();
        assert!((total - 10_000.0).abs() < 0.001);
        // The original divides the flexible weight of the load between the
        // passengers and the cargo, so the weight of one passenger is the
        // share of the passengers and not the weight of the order.
        assert_eq!(outcome.fields["plannedZfwKg"], 50_000.0);
        assert_eq!(outcome.fields["passengerCount"], 53);
        let weight_per_person = outcome.fields["passengerWeightPerPersonKg"]
            .as_f64()
            .expect("the weight of one passenger");
        assert!((weight_per_person - 10_000.0 * 4_240.0 / 10_040.0 / 53.0).abs() < 0.001);
        let cargo = outcome.fields["cargoWeightKg"]
            .as_f64()
            .expect("the weight of the cargo");
        assert!((cargo - (10_000.0 - 53.0 * weight_per_person)).abs() < 0.001);
        assert_eq!(outcome.fields["zfwMatched"], true);
        assert_eq!(outcome.fields["zfwToleranceKg"], 1.0);
        let zfw = outcome.zfw.expect("the state of the zero fuel weight");
        assert_eq!(zfw["State"], "matched");
    }

    #[tokio::test]
    async fn writes_the_nine_stations_of_the_ifly_737_max() {
        let aircraft = Arc::new(RecordingAircraft::new().with_stations(vec![
            (1, "Cabin 1"),
            (2, "Cabin 2"),
            (3, "Cabin 3"),
            (4, "Cabin 4"),
            (5, "Cabin 5"),
            (6, "Cabin 6"),
            (7, "Cabin 7"),
            (8, "Hold 1"),
            (9, "Hold 2"),
        ]));
        let ops: Arc<dyn AircraftOps> = aircraft.clone();
        let status = FuelingStatusStore::default();
        let context = station_context(
            IFLY_737MAX_PAYLOAD_ROUTE,
            10_000.0,
            &[1, 2, 3, 4, 5, 6, 7],
            &[8, 9],
        );

        let outcome = super::ifly_737max_zfw(&ops, &order(Some(50_000.0)), &context, &status)
            .await
            .expect("the load of the aircraft");

        // The original writes the nine stations of the aircraft in one
        // structure of the simulator. The port writes them one by one.
        let writes = aircraft.station_writes();
        assert_eq!(writes.len(), 9);
        let total = writes.iter().map(|(_, weight)| *weight).sum::<f64>();
        assert!((total - 10_000.0).abs() < 0.001);
        // The original gives every passenger eighty-eight kilograms and
        // divides them over the seven cabins.
        let passengers = writes
            .iter()
            .filter(|(index, _)| *index <= 7)
            .map(|(_, weight)| *weight)
            .sum::<f64>();
        assert!((passengers - 92.0 * 88.0).abs() < 0.001);
        assert_eq!(outcome.fields["passengerCount"], 92);
        assert_eq!(outcome.fields["passengerWeightPerPersonKg"], 88.0);
        assert_eq!(outcome.fields["plannedZfwKg"], 50_000.0);
        assert_eq!(outcome.fields["zfwMatched"], true);
        assert_eq!(outcome.fields["zfwToleranceKg"], 1.0);
        let zfw = outcome.zfw.expect("the state of the zero fuel weight");
        assert_eq!(zfw["State"], "matched");
    }
}
