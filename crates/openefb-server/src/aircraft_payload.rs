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
//!   its right CDU.
//!
//! The source is the decompiled `WebServer.cs` and `Program.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{json, Map, Value};

use crate::aircraft_ops::AircraftOps;
use crate::fuel_core::{requested_passenger_kg, PayloadOrder};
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
) -> Result<PayloadOutcome, PayloadFailure> {
    match context.route {
        TFDI_MD11_PAYLOAD_ROUTE => tfdi_md11_zfw(ops, order, context, status).await,
        INIBUILDS_A350_PAYLOAD_ROUTE => inibuilds_a350_setzfw(ops, order, context, status).await,
        BBS_757_PAYLOAD_ROUTE => bbs_757_lvars(ops, order, context).await,
        PMDG_737_PAYLOAD_ROUTE => {
            pmdg_737_cdu_zfw(ops, order, context, manual_unit_is_kg, status).await
        }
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
        absolute_target_kg, bbs_757_lvars, confirm_zfw, tfdi_md11_zfw, zfw_status, PayloadContext,
        PayloadFailure, BBS_757_PAYLOAD_ROUTE, INIBUILDS_A350_PAYLOAD_ROUTE, POUNDS_PER_KILOGRAM,
        TFDI_MD11_PAYLOAD_ROUTE,
    };
    use crate::aircraft_ops::{AircraftFuture, AircraftOps, FuelTankStatus, PayloadStationInfo};
    use crate::fuel_core::PayloadOrder;
    use crate::simdata::FuelingStatusStore;
    use serde_json::Value;
    use std::sync::{Arc, Mutex};

    /// An aircraft that records the writes of the adapters.
    struct RecordingAircraft {
        variables: Mutex<Vec<(String, f64)>>,
        events: Mutex<Vec<(u32, String, u32, u32)>>,
        zfw_kg: Mutex<Option<f64>>,
        readback_offset: Mutex<f64>,
    }

    impl RecordingAircraft {
        fn new() -> Self {
            Self {
                variables: Mutex::new(Vec::new()),
                events: Mutex::new(Vec::new()),
                zfw_kg: Mutex::new(None),
                readback_offset: Mutex::new(0.0),
            }
        }

        fn variables(&self) -> Vec<(String, f64)> {
            self.variables.lock().map(|v| v.clone()).unwrap_or_default()
        }

        fn events(&self) -> Vec<(u32, String, u32, u32)> {
            self.events.lock().map(|v| v.clone()).unwrap_or_default()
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
            Vec::new()
        }

        fn empty_weight_kg(&self) -> f64 {
            40_000.0
        }

        fn payload_kg(&self) -> f64 {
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
            _index: i64,
            _weight_kg: f64,
        ) -> AircraftFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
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
}
