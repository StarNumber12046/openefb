//! The disembarkation of an arrival.
//!
//! The original connector offers the disembarkation of an arrival when the
//! flight of the pilot ends, and it lets the operator choose between GSX and
//! the instant reset of MSFS. The offer keeps its phase, so that the
//! frontend may follow the progress of the disembarkation and the security
//! of the aircraft.
//!
//! The routes of the original are:
//!
//! - `GET /efbx/disembarkation/status` publishes the state of the offer.
//! - `POST /efbx/disembarkation/start` starts the disembarkation.
//! - `POST /efbx/disembarkation/complete` ends the disembarkation of GSX
//!   early and clears the payload of the aircraft.
//! - `POST /efbx/disembarkation/secure-aircraft` removes the equipment of
//!   the passengers and closes the doors of the aircraft.
//!
//! The source is the decompiled `WebServer.cs` of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// The largest body that the routes of the disembarkation accept.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// The phase of an offer that waits for the operator.
const PHASE_OFFERED: &str = "offered";

/// The phase of an offer that asks GSX to deboard the passengers.
const PHASE_REQUESTING: &str = "requesting";

/// The phase of an offer that GSX deboards the passengers.
const PHASE_TRIGGERED: &str = "triggered";

/// The phase of an offer that clears the payload of the aircraft.
const PHASE_COMPLETING: &str = "completing";

/// The phase of an offer that ended.
const PHASE_COMPLETED: &str = "completed";

/// The phase of an offer that failed.
const PHASE_FAILED: &str = "failed";

/// The phase of the security of an aircraft that nobody asked for.
const SECURE_NOT_REQUESTED: &str = "not_requested";

/// The phase of the security of an aircraft that runs.
const SECURE_SECURING: &str = "securing";

/// The phase of the security of an aircraft that ended.
const SECURE_COMPLETED: &str = "completed";

/// The phase of the security of an aircraft that the operator refused.
const SECURE_DECLINED: &str = "declined";

/// The phase of the security of an aircraft that failed.
const SECURE_FAILED: &str = "failed";

/// The name of the local variable of GSX that holds the state of the
/// deboarding.
const GSX_DEBOARDING_STATE: &str = "L:FSDT_GSX_DEBOARDING_STATE";

/// The name of the local variable of GSX that holds the timeout of the menu.
const GSX_MENU_TIMEOUT: &str = "L:FSDT_GSX_SET_MENU_TIMEOUT";

/// The window in which the sample of the local variables of GSX is fresh.
const GSX_LVAR_FRESHNESS: Duration = Duration::from_secs(5);

/// The time that the port keeps the sample of the local variables of GSX.
const GSX_LVAR_CACHE: Duration = Duration::from_millis(500);

/// The deadline of the menu of GSX that offers the deboarding.
const GSX_MENU_DEADLINE: Duration = Duration::from_secs(12);

/// The deadline of the confirmation that GSX began the deboarding.
const GSX_CONFIRM_DEADLINE: Duration = Duration::from_secs(12);

/// The offer of the disembarkation of an arrival.
///
/// The original keeps the offer in the record `DisembarkOffer` of the
/// connector, with the names of its fields.
#[derive(Clone, Debug)]
pub(crate) struct DisembarkOffer {
    /// The identifier of the flight that the offer belongs to.
    pub id: String,
    /// The title of the aircraft of the arrival.
    pub aircraft: String,
    /// The way that the operator chose to disembark the passengers.
    pub method: String,
    /// The phase of the disembarkation.
    pub phase: String,
    /// The reason why the disembarkation failed.
    pub error: String,
    /// The phase of the security of the aircraft.
    pub secure_phase: String,
    /// The reason why the security of the aircraft failed.
    pub secure_error: String,
    /// The operation of the payload that the offer belongs to.
    pub payload_operation_id: u64,
    /// The moment of the request of the disembarkation.
    pub requested_utc: SystemTime,
}

impl DisembarkOffer {
    /// Builds an offer that waits for the operator.
    fn new(id: &str, aircraft: &str) -> Self {
        Self {
            id: id.to_owned(),
            aircraft: aircraft.to_owned(),
            method: String::new(),
            phase: PHASE_OFFERED.to_owned(),
            error: String::new(),
            secure_phase: SECURE_NOT_REQUESTED.to_owned(),
            secure_error: String::new(),
            payload_operation_id: 0,
            requested_utc: SystemTime::now(),
        }
    }
}

/// The facts of the offer that the turnaround publishes.
#[derive(Clone, Debug, Default)]
pub(crate) struct DisembarkFacts {
    /// The identifier of the flight of the offer.
    pub id: String,
    /// The phase of the disembarkation.
    pub phase: String,
    /// The reason why the disembarkation failed.
    pub error: String,
    /// The phase of the security of the aircraft.
    pub secure_phase: String,
}

/// The sample of the local variables of GSX.
///
/// The original reads the local variables of GSX in the background and keeps
/// the moment of the reading, so that it knows whether the sample belongs to
/// the current cycle of the disembarkation.
#[derive(Clone, Copy, Debug)]
struct GsxLVarSample {
    /// The moment of the reading.
    read_at: SystemTime,
    /// The state of the deboarding of GSX.
    deboarding_state: Option<i64>,
    /// The timeout of the menu of GSX, in seconds.
    menu_timeout_seconds: Option<f64>,
}

impl GsxLVarSample {
    /// Whether the sample is still fresh.
    fn is_fresh(&self, now: SystemTime) -> bool {
        now.duration_since(self.read_at)
            .map(|age| age <= GSX_LVAR_FRESHNESS)
            .unwrap_or(false)
    }
}

/// The state that the disembarkation shares between its routes.
#[derive(Default)]
struct Inner {
    /// The offer of the disembarkation.
    offer: Option<DisembarkOffer>,
    /// The number of the operations of the payload.
    ///
    /// The original keeps the number of the operation of the weight of the
    /// payload in a static field, so that it knows whether the payload
    /// changed while the disembarkation ran.
    payload_operation: u64,
    /// The last sample of the local variables of GSX.
    lvar: Option<GsxLVarSample>,
}

/// The offer of the disembarkation of an arrival.
///
/// The original keeps the offer in a static field and guards it with a lock,
/// so the port keeps it in the state of the server.
#[derive(Default)]
pub(crate) struct Disembarkation {
    inner: Mutex<Inner>,
}

impl Disembarkation {
    /// Builds an offer that knows no arrival.
    pub fn new() -> Self {
        Self::default()
    }

    /// Offers the disembarkation of an arrival.
    ///
    /// The original forgets the offer when the flight of the pilot broke and
    /// offers a new one when the flight changed.
    pub fn offer(&self, flight_id: &str, break_reason: Option<&str>, aircraft: &str) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        if break_reason.is_some_and(|reason| !reason.trim().is_empty()) {
            guard.offer = None;
            return;
        }
        if guard.offer.as_ref().map(|offer| offer.id.as_str()) != Some(flight_id) {
            guard.offer = Some(DisembarkOffer::new(flight_id, aircraft));
            // The original reads the local variables of GSX in the
            // background, so the sample of the new cycle is never older than
            // the request.
            guard.lvar = None;
        }
    }

    /// Whether the disembarkation of an arrival runs now.
    ///
    /// The original refuses the import of a plan of SimBrief while the
    /// disembarkation of an arrival runs, because the aircraft of the
    /// arrival is still in the simulator.
    pub fn blocks_the_import_of_a_plan(&self) -> bool {
        self.with_offer(|offer| {
            let Some(current) = offer.as_ref() else {
                return false;
            };
            if !matches!(current.method.as_str(), "gsx" | "msfs_instant") {
                return false;
            }
            matches!(
                current.phase.as_str(),
                PHASE_REQUESTING | PHASE_TRIGGERED | PHASE_COMPLETING
            )
        })
    }

    /// The facts of the offer that the turnaround publishes.
    pub fn facts(&self) -> DisembarkFacts {
        let Ok(guard) = self.inner.lock() else {
            return DisembarkFacts::default();
        };
        match guard.offer.as_ref() {
            Some(offer) => DisembarkFacts {
                id: offer.id.clone(),
                phase: offer.phase.clone(),
                error: offer.error.clone(),
                secure_phase: offer.secure_phase.clone(),
            },
            None => DisembarkFacts::default(),
        }
    }

    /// Runs an operation on the offer.
    fn with_offer<R>(&self, operation: impl FnOnce(&mut Option<DisembarkOffer>) -> R) -> R {
        let Ok(mut guard) = self.inner.lock() else {
            return operation(&mut None);
        };
        operation(&mut guard.offer)
    }

    /// Runs an operation on the state of the disembarkation.
    fn with_state<R>(&self, operation: impl FnOnce(&mut Inner) -> R) -> R {
        let Ok(mut guard) = self.inner.lock() else {
            return operation(&mut Inner::default());
        };
        operation(&mut guard)
    }

    /// The number of the current operation of the payload.
    fn payload_operation(&self) -> u64 {
        self.with_state(|inner| inner.payload_operation)
    }

    /// Refuses the cleanup of the aircraft of an arrival.
    ///
    /// The original refuses the decision of the operator when the
    /// disembarkation of the arrival does not wait for it any more.
    pub fn decline_cleanup(&self) -> Result<(), String> {
        self.with_offer(|offer| {
            let Some(current) = offer.as_mut() else {
                return Err("The arrival cleanup decision is no longer current.".to_owned());
            };
            if current.phase != PHASE_COMPLETED {
                return Err("The arrival cleanup decision is no longer current.".to_owned());
            }
            current.secure_phase = SECURE_DECLINED.to_owned();
            current.secure_error.clear();
            Ok(())
        })
    }
}

/// The response of `GET /efbx/disembarkation/status`.
///
/// The original forgets the offer when the aircraft of the arrival changed,
/// when the aircraft left the ground, when it moves or when one of its
/// engines runs.
pub(crate) async fn status(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/disembarkation/status");
    }
    json_response(StatusCode::OK, status_value(&state))
}

/// The state of the offer of the disembarkation.
fn status_value(state: &AppState) -> Value {
    let snapshot = state.sim_state.snapshot();
    state.disembarkation().with_offer(|offer| {
        if let Some(current) = offer.as_ref() {
            if snapshot.connected && !offer_matches_the_aircraft(current, &snapshot) {
                *offer = None;
            }
        }
        match offer.as_ref() {
            Some(current) => {
                let method = if matches!(
                    current.phase.as_str(),
                    PHASE_REQUESTING | PHASE_TRIGGERED | PHASE_COMPLETING
                ) {
                    current.method.clone()
                } else {
                    String::new()
                };
                json!({
                    "id": current.id,
                    "phase": current.phase,
                    "method": method,
                    "error": current.error,
                    "securePhase": current.secure_phase,
                    "secureError": current.secure_error,
                })
            }
            None => json!({
                "id": "",
                "phase": "idle",
                "method": "",
                "error": "",
                "securePhase": "not_available",
                "secureError": "",
            }),
        }
    })
}

/// Whether the aircraft of the offer still stands still on the ground.
///
/// The original keeps the offer when the engine state of the aircraft is not
/// known yet, because it only forgets the offer when an engine runs.
fn offer_matches_the_aircraft(
    offer: &DisembarkOffer,
    snapshot: &crate::sim_state::SimState,
) -> bool {
    let title = snapshot.title.clone().unwrap_or_default();
    if offer.aircraft != title {
        return false;
    }
    if !snapshot.location.on_ground {
        return false;
    }
    let ground_speed = snapshot.location.ground_speed.abs();
    if ground_speed.is_finite() && ground_speed > 0.5 {
        return false;
    }
    !snapshot
        .location
        .engines_running
        .iter()
        .any(|running| *running)
}

/// The response of `POST /efbx/disembarkation/start`.
pub(crate) async fn start(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/disembarkation/start");
    }

    // The original refuses the disembarkation of an aircraft that eBrief
    // does not support.
    if !super::fuel_api::aircraft_routes(&state).supported {
        return start_failure(
            &state,
            "disembarkation_start_failed",
            super::fuel_api::UNSUPPORTED_AIRCRAFT,
        );
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(message) => {
            return start_failure(&state, "disembarkation_start_failed", &message);
        }
    };

    let method_name = body
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if !matches!(method_name.as_str(), "gsx" | "msfs_instant") {
        return start_failure(
            &state,
            "disembarkation_start_failed",
            "Choose GSX or MSFS Instant to commence disembarkation.",
        );
    }

    // The original refuses the disembarkation while the aircraft may not be
    // reset.
    if let Some(reason) =
        crate::aircraft_context::aircraft_reset_block_reason(&state.sim_state.snapshot())
    {
        return start_failure(&state, "disembarkation_start_failed", &reason);
    }

    let requested_id = body
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let title = state.sim_state.snapshot().title.clone().unwrap_or_default();

    // The original accepts the request only when the offer of the arrival is
    // still the current one.
    let payload_operation = state.disembarkation().payload_operation();
    let accepted = state.disembarkation().with_offer(|offer| {
        let Some(current) = offer.as_mut() else {
            return false;
        };
        if current.id != requested_id || current.aircraft != title {
            return false;
        }
        if current.phase != PHASE_OFFERED {
            return false;
        }
        current.phase = PHASE_REQUESTING.to_owned();
        current.method = method_name.clone();
        current.payload_operation_id = payload_operation;
        current.requested_utc = SystemTime::now();
        current.error.clear();
        true
    });
    if !accepted {
        return start_failure(
            &state,
            "disembarkation_start_failed",
            "This arrival is no longer current.",
        );
    }

    if method_name == "gsx" {
        match start_gsx_deboarding(&state).await {
            Ok(()) => {
                state.disembarkation().with_offer(|offer| {
                    if let Some(current) = offer.as_mut() {
                        if current.phase == PHASE_REQUESTING {
                            current.phase = PHASE_TRIGGERED.to_owned();
                        }
                    }
                });
                monitor_completion(&state);
            }
            Err(failure) => {
                state.disembarkation().with_offer(|offer| {
                    if let Some(current) = offer.as_mut() {
                        if current.phase == PHASE_REQUESTING {
                            current.phase = PHASE_OFFERED.to_owned();
                            current.error = failure.message.clone();
                        }
                    }
                });
                return start_failure(&state, failure.code, &failure.message);
            }
        }
    } else {
        state.disembarkation().with_offer(|offer| {
            if let Some(current) = offer.as_mut() {
                current.phase = PHASE_COMPLETING.to_owned();
            }
        });
        if let Err(error) = complete_payload_reset(&state).await {
            state.disembarkation().with_offer(|offer| {
                if let Some(current) = offer.as_mut() {
                    if current.phase == PHASE_COMPLETING {
                        current.phase = PHASE_OFFERED.to_owned();
                        current.error = error.clone();
                    }
                }
            });
            return start_failure(&state, "disembarkation_start_failed", &error);
        }
        state.disembarkation().with_offer(|offer| {
            if let Some(current) = offer.as_mut() {
                current.phase = PHASE_COMPLETED.to_owned();
            }
        });
    }

    json_response(StatusCode::OK, status_value(&state))
}

/// The response of `POST /efbx/disembarkation/complete`.
pub(crate) async fn complete(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/disembarkation/complete");
    }

    if !super::fuel_api::aircraft_routes(&state).supported {
        return complete_failure(super::fuel_api::UNSUPPORTED_AIRCRAFT);
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(message) => return complete_failure(&message),
    };
    let requested_id = body
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let title = state.sim_state.snapshot().title.clone().unwrap_or_default();

    // The original accepts the request only when the offer of the arrival is
    // still the current one.
    let phase = state.disembarkation().with_offer(|offer| {
        let current = offer.as_ref()?;
        if current.id != requested_id || current.aircraft != title {
            return None;
        }
        Some(current.phase.clone())
    });
    match phase.as_deref() {
        None => return complete_failure("This arrival is no longer current."),
        Some(PHASE_COMPLETED) => {}
        Some(PHASE_TRIGGERED) => {}
        Some(_) => return complete_failure("GSX deboarding is not currently active."),
    }

    if phase.as_deref() == Some(PHASE_TRIGGERED) {
        // The original refuses the completion when the aircraft may not be
        // reset any more.
        if let Some(reason) = check_reset_current(&state) {
            return complete_failure(&reason);
        }
        state.disembarkation().with_offer(|offer| {
            if let Some(current) = offer.as_mut() {
                current.phase = PHASE_COMPLETING.to_owned();
                current.error.clear();
            }
        });

        if let Err(error) = abort_gsx_deboarding(&state).await {
            state.disembarkation().with_offer(|offer| {
                if let Some(current) = offer.as_mut() {
                    if current.phase == PHASE_COMPLETING {
                        current.phase = PHASE_FAILED.to_owned();
                        current.error = error.clone();
                    }
                }
            });
            return complete_failure(&error);
        }
        if let Err(error) = complete_payload_reset(&state).await {
            state.disembarkation().with_offer(|offer| {
                if let Some(current) = offer.as_mut() {
                    if current.phase == PHASE_COMPLETING {
                        current.phase = PHASE_FAILED.to_owned();
                        current.error = error.clone();
                    }
                }
            });
            return complete_failure(&error);
        }
        state.disembarkation().with_offer(|offer| {
            if let Some(current) = offer.as_mut() {
                current.phase = PHASE_COMPLETED.to_owned();
            }
        });
    }

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "status": status_value(&state),
        }),
    )
}

/// The response of `POST /efbx/disembarkation/secure-aircraft`.
pub(crate) async fn secure_aircraft(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/disembarkation/secure-aircraft");
    }

    if !super::fuel_api::aircraft_routes(&state).supported {
        return secure_failure(super::fuel_api::UNSUPPORTED_AIRCRAFT);
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(message) => return secure_failure(&message),
    };
    let requested_id = body
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let title = state.sim_state.snapshot().title.clone().unwrap_or_default();

    let secure_phase = state.disembarkation().with_offer(|offer| {
        let current = offer.as_ref()?;
        if current.id != requested_id
            || current.aircraft != title
            || current.phase != PHASE_COMPLETED
        {
            return None;
        }
        Some(current.secure_phase.clone())
    });
    match secure_phase.as_deref() {
        None => return secure_failure("This completed disembarkation is no longer current."),
        Some(SECURE_COMPLETED) => {}
        Some(SECURE_SECURING) => return secure_failure("The aircraft is already being secured."),
        Some(_) => {
            if let Some(reason) =
                crate::aircraft_context::aircraft_reset_block_reason(&state.sim_state.snapshot())
            {
                return secure_failure(&reason);
            }
            state.disembarkation().with_offer(|offer| {
                if let Some(current) = offer.as_mut() {
                    current.secure_phase = SECURE_SECURING.to_owned();
                    current.secure_error.clear();
                }
            });
        }
    }

    if secure_phase.as_deref() != Some(SECURE_COMPLETED) {
        if let Err(error) = secure_the_aircraft(&state).await {
            state.disembarkation().with_offer(|offer| {
                if let Some(current) = offer.as_mut() {
                    if current.secure_phase == SECURE_SECURING {
                        current.secure_phase = SECURE_FAILED.to_owned();
                        current.secure_error = error.clone();
                    }
                }
            });
            return secure_failure(&error);
        }
        state.disembarkation().with_offer(|offer| {
            if let Some(current) = offer.as_mut() {
                current.secure_phase = SECURE_COMPLETED.to_owned();
            }
        });
    }

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "status": status_value(&state),
        }),
    )
}

/// The failure of the start of the disembarkation.
struct StartFailure {
    /// The code of the failure.
    code: &'static str,
    /// The reason of the failure.
    message: String,
}

/// The answer of the connector when the disembarkation did not start.
fn start_failure(state: &AppState, code: &str, message: &str) -> Response {
    json_response(
        StatusCode::CONFLICT,
        json!({
            "success": false,
            "code": code,
            "error": message,
            "status": status_value(state),
        }),
    )
}

/// The answer of the connector when the disembarkation did not complete.
fn complete_failure(message: &str) -> Response {
    json_response(
        StatusCode::CONFLICT,
        json!({
            "success": false,
            "error": message,
        }),
    )
}

/// The answer of the connector when the aircraft was not secured.
fn secure_failure(message: &str) -> Response {
    json_response(
        StatusCode::CONFLICT,
        json!({
            "success": false,
            "error": message,
        }),
    )
}

/// Checks that the aircraft may still be reset.
///
/// The original checks that the offer of the arrival is still the current
/// one, that the operation of the payload did not change and that the
/// aircraft stands still on the ground.
fn check_reset_current(state: &AppState) -> Option<String> {
    let snapshot = state.sim_state.snapshot();
    let title = snapshot.title.clone().unwrap_or_default();
    let payload_operation = state.disembarkation().payload_operation();
    let current = state.disembarkation().with_offer(|offer| {
        offer
            .as_ref()
            .map(|current| (current.aircraft.clone(), current.payload_operation_id))
    });
    match current {
        None => return Some("Arrival or payload operation changed.".to_owned()),
        Some((aircraft, operation)) => {
            if aircraft != title || operation != payload_operation {
                return Some("Arrival or payload operation changed.".to_owned());
            }
        }
    }
    if let Some(reason) = crate::aircraft_context::aircraft_reset_block_reason(&snapshot) {
        return Some(reason);
    }
    if !snapshot.location.on_ground
        || !snapshot.location.ground_speed.is_finite()
        || snapshot.location.ground_speed.abs() > 0.5
    {
        return Some("Aircraft is no longer parked on the ground.".to_owned());
    }
    None
}

/// Clears the payload of the aircraft.
///
/// The original calls its own route of the reset of the aircraft, so the
/// port shares the same work with it.
async fn complete_payload_reset(state: &AppState) -> Result<(), String> {
    let (status, payload) = super::fuel_api::reset_aircraft_state(state, true).await;
    if status.is_success() && payload.get("success").and_then(Value::as_bool) == Some(true) {
        state.disembarkation().with_state(|inner| {
            inner.payload_operation += 1;
        });
        Ok(())
    } else {
        Err(payload
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or("Payload reset failed.")
            .to_owned())
    }
}

/// Starts the deboarding of GSX.
///
/// The original closes the menu of GSX, opens it again, waits until the menu
/// stays the same twice, chooses the entry of the deboarding and waits until
/// GSX began the deboarding.
async fn start_gsx_deboarding(state: &AppState) -> Result<(), StartFailure> {
    let service = state.gsx();
    if !service.is_connected() || !service.is_gsx_running() {
        return Err(StartFailure {
            code: "disembarkation_start_failed",
            message: "GSX is not running.".to_owned(),
        });
    }

    let closed = service.send_command("menu.close", None).await;
    if !closed.success {
        return Err(StartFailure {
            code: "disembarkation_start_failed",
            message: if closed.error.trim().is_empty() {
                "Could not close the GSX menu.".to_owned()
            } else {
                closed.error
            },
        });
    }

    // The original waits until the menu of GSX disappeared.
    let close_deadline = std::time::Instant::now() + Duration::from_secs(4);
    while std::time::Instant::now() < close_deadline {
        if !menu_is_shown(&service.state()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let opened = service.send_command("menu.open", None).await;
    if !opened.success {
        return Err(StartFailure {
            code: "disembarkation_start_failed",
            message: if opened.error.trim().is_empty() {
                "Could not open the GSX menu.".to_owned()
            } else {
                opened.error
            },
        });
    }

    let index = match wait_for_deboarding_entry(&service, GSX_MENU_DEADLINE).await {
        Ok(index) => index,
        Err(failure) => {
            let _ = service.send_command("menu.close", None).await;
            return Err(failure);
        }
    };

    let picked = service
        .send_command("menu.pick", Some(json!({ "index": index })))
        .await;
    if !picked.success {
        return Err(StartFailure {
            code: "disembarkation_start_failed",
            message: if picked.error.trim().is_empty() {
                "GSX rejected the Deboarding menu entry.".to_owned()
            } else {
                picked.error
            },
        });
    }

    confirm_deboarding_started(state, &service).await
}

/// Waits for the entry of the deboarding in the menu of GSX.
///
/// The original waits until the menu of GSX stays the same twice, so that it
/// does not choose an entry of a menu that is still opening.
async fn wait_for_deboarding_entry(
    service: &Arc<crate::gsx::GsxService>,
    deadline: Duration,
) -> Result<usize, StartFailure> {
    let deadline = std::time::Instant::now() + deadline;
    let mut previous_signature = String::new();
    let mut stable_reads = 0;

    while std::time::Instant::now() < deadline {
        let state = service.state();
        if menu_is_shown(&state) {
            let entries = menu_entries(&state);
            if !entries.is_empty() {
                let signature = entries.join("\u{1f}");
                stable_reads = if signature == previous_signature {
                    stable_reads + 1
                } else {
                    1
                };
                previous_signature = signature;
                if stable_reads >= 2 {
                    let matches: Vec<usize> = entries
                        .iter()
                        .enumerate()
                        .filter(|(_, label)| normalise_gsx_text(label).contains("deboard"))
                        .map(|(index, _)| index)
                        .collect();
                    if matches.is_empty() {
                        return Err(StartFailure {
                            code: "gsx_stand_not_detected",
                            message:
                                "Aircraft not detected at a GSX stand, please move to a recognised GSX stand"
                                    .to_owned(),
                        });
                    }
                    if matches.len() != 1 {
                        return Err(StartFailure {
                            code: "disembarkation_start_failed",
                            message:
                                "GSX exposed multiple Deboarding menu entries; none was selected."
                                    .to_owned(),
                        });
                    }
                    if menu_entry_disabled(&state, matches[0]) {
                        return Err(StartFailure {
                            code: "disembarkation_start_failed",
                            message: "GSX has disabled the Deboarding menu entry.".to_owned(),
                        });
                    }
                    return Ok(matches[0]);
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    Err(StartFailure {
        code: "gsx_stand_not_detected",
        message: "Aircraft not detected at a GSX stand, please move to a recognised GSX stand"
            .to_owned(),
    })
}

/// Waits until GSX began the deboarding of the passengers.
///
/// The original watches the service of GSX and the local variable of GSX
/// that holds the state of the deboarding. It waits longer when GSX asks the
/// operator to choose how the passengers reach the aircraft.
async fn confirm_deboarding_started(
    state: &AppState,
    service: &Arc<crate::gsx::GsxService>,
) -> Result<(), StartFailure> {
    let requested_utc = state
        .disembarkation()
        .with_offer(|offer| offer.as_ref().map(|current| current.requested_utc));
    let mut deadline = std::time::Instant::now() + GSX_CONFIRM_DEADLINE;
    let mut access_choice_since: Option<std::time::Instant> = None;
    let mut access_choice_missing_since: Option<std::time::Instant> = None;
    let mut access_choice_resolved: Option<std::time::Instant> = None;
    while std::time::Instant::now() < deadline {
        let gsx_state = service.state();
        if let Some(service_state) = gsx_service_state(&gsx_state, "Deboarding") {
            if gsx_service_is_in_progress(&service_state) {
                return Ok(());
            }
        }

        if let Some(sample) = read_gsx_lvars(state).await {
            // The original accepts the sample only when it is fresh and when
            // it belongs to the cycle of the request.
            let current = sample.is_fresh(SystemTime::now())
                && requested_utc.is_some_and(|requested| sample.read_at > requested);
            if current {
                // The original accepts the states four and five, because they
                // mean that GSX began the deboarding.
                if sample
                    .deboarding_state
                    .is_some_and(|value| (4..=5).contains(&value))
                {
                    return Ok(());
                }
            }
        }

        // The original refuses the deboarding when GSX asks the operator to
        // choose the position of the aircraft.
        if menu_asks_for_a_position(&gsx_state) {
            let _ = service.send_command("menu.close", None).await;
            return Err(StartFailure {
                code: "gsx_stand_not_detected",
                message:
                    "Aircraft not detected at a GSX stand, please move to a recognised GSX stand"
                        .to_owned(),
            });
        }

        // The original waits for the choice of the access of the passengers
        // when GSX asks for it.
        let passenger_access_choice = menu_offers_the_access_of_the_passengers(&gsx_state);
        if passenger_access_choice {
            let since = *access_choice_since.get_or_insert(std::time::Instant::now());
            access_choice_missing_since = None;
            let menu_timeout = read_gsx_lvars(state)
                .await
                .and_then(|sample| sample.menu_timeout_seconds)
                .filter(|seconds| seconds.is_finite() && *seconds >= 3.0 && *seconds <= 600.0)
                .unwrap_or(30.0);
            let extended = since + Duration::from_secs_f64(menu_timeout + 5.0 + 12.0);
            if extended > deadline {
                deadline = extended;
            }
        } else if access_choice_since.is_some() && access_choice_resolved.is_none() {
            let since = *access_choice_missing_since.get_or_insert(std::time::Instant::now());
            if std::time::Instant::now().duration_since(since) >= Duration::from_millis(750) {
                let resolved = std::time::Instant::now();
                access_choice_resolved = Some(resolved);
                let extended = resolved + Duration::from_secs(17);
                if extended > deadline {
                    deadline = extended;
                }
            }
        }

        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    Err(StartFailure {
        code: "disembarkation_start_failed",
        message: "GSX did not begin deboarding.".to_owned(),
    })
}

/// Stops the deboarding of GSX.
///
/// The original chooses the service of the deboarding in the menu of GSX and
/// then chooses the option that stops it.
async fn abort_gsx_deboarding(state: &AppState) -> Result<(), String> {
    let service = state.gsx();
    if !service.is_connected() || !service.is_gsx_running() {
        return Err("GSX is not running.".to_owned());
    }

    let closed = service.send_command("menu.close", None).await;
    if !closed.success {
        return Err(if closed.error.trim().is_empty() {
            "GSX did not close its current menu.".to_owned()
        } else {
            closed.error
        });
    }
    tokio::time::sleep(Duration::from_millis(700)).await;

    let opened = service.send_command("menu.open", None).await;
    if !opened.success {
        return Err(if opened.error.trim().is_empty() {
            "GSX did not open its services menu.".to_owned()
        } else {
            opened.error
        });
    }

    let index = wait_for_menu_entry(&service, "deboarding", Duration::from_secs(12)).await;
    let Some(index) = index else {
        return Err("Could not find the active GSX deboarding service in the menu.".to_owned());
    };
    let picked = service
        .send_command("menu.pick", Some(json!({ "index": index })))
        .await;
    if !picked.success {
        return Err(if picked.error.trim().is_empty() {
            "GSX did not open the deboarding service.".to_owned()
        } else {
            picked.error
        });
    }

    let stop = wait_for_menu_entry(&service, "abort", Duration::from_secs(12))
        .await
        .or(wait_for_menu_entry(&service, "stop", Duration::from_secs(3)).await);
    let Some(stop) = stop else {
        return Err("Could not find the GSX option that stops the deboarding.".to_owned());
    };
    let stopped = service
        .send_command("menu.pick", Some(json!({ "index": stop })))
        .await;
    if !stopped.success {
        return Err(if stopped.error.trim().is_empty() {
            "GSX did not stop the deboarding.".to_owned()
        } else {
            stopped.error
        });
    }
    Ok(())
}

/// Waits for an entry of the menu of GSX.
async fn wait_for_menu_entry(
    service: &Arc<crate::gsx::GsxService>,
    needle: &str,
    deadline: Duration,
) -> Option<usize> {
    let deadline = std::time::Instant::now() + deadline;
    while std::time::Instant::now() < deadline {
        let state = service.state();
        if menu_is_shown(&state) {
            let entries = menu_entries(&state);
            if let Some(index) = entries
                .iter()
                .position(|label| normalise_gsx_text(label).contains(needle))
            {
                return Some(index);
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    None
}

/// Removes the equipment of the passengers and closes the doors.
///
/// The original asks GSX to remove the equipment of the passengers and then
/// closes every door that the profile of the aircraft names.
async fn secure_the_aircraft(state: &AppState) -> Result<(), String> {
    retract_passenger_equipment(state).await?;
    close_mapped_doors(state).await;
    Ok(())
}

/// Asks GSX to remove the equipment of the passengers.
///
/// The original asks GSX to stop the service of the jetways and the service
/// of the stairs, so that the equipment of the passengers leaves the
/// aircraft.
async fn retract_passenger_equipment(state: &AppState) -> Result<(), String> {
    let service = state.gsx();
    if !service.is_connected() || !service.is_gsx_running() {
        // The original needs GSX for the equipment of the passengers, but it
        // closes the doors of the aircraft even when GSX does not run.
        return Ok(());
    }

    for equipment in ["OperateJetways", "OperateStairs"] {
        let state_document = service.state();
        if gsx_service_state(&state_document, equipment).is_none() {
            // The original skips the equipment that GSX does not offer.
            continue;
        }
        let closed = service.send_command("menu.close", None).await;
        if !closed.success {
            return Err(if closed.error.trim().is_empty() {
                "GSX did not close its current menu.".to_owned()
            } else {
                closed.error
            });
        }
        tokio::time::sleep(Duration::from_millis(700)).await;

        let opened = service.send_command("menu.open", None).await;
        if !opened.success {
            return Err(if opened.error.trim().is_empty() {
                "GSX did not open its services menu.".to_owned()
            } else {
                opened.error
            });
        }

        let index =
            wait_for_menu_entry(&service, &equipment.to_lowercase(), Duration::from_secs(12)).await;
        let Some(index) = index else {
            // The original skips the equipment that GSX does not offer in its
            // menu.
            continue;
        };
        let picked = service
            .send_command("menu.pick", Some(json!({ "index": index })))
            .await;
        if !picked.success {
            return Err(if picked.error.trim().is_empty() {
                format!("GSX did not open the {equipment} service.")
            } else {
                picked.error
            });
        }

        let stop = wait_for_menu_entry(&service, "remove", Duration::from_secs(6))
            .await
            .or(wait_for_menu_entry(&service, "stop", Duration::from_secs(3)).await)
            .or(wait_for_menu_entry(&service, "deactivate", Duration::from_secs(3)).await);
        if let Some(stop) = stop {
            let _ = service
                .send_command("menu.pick", Some(json!({ "index": stop })))
                .await;
        }
    }
    Ok(())
}

/// Closes every door that the profile of the aircraft names.
async fn close_mapped_doors(state: &AppState) {
    let Some(catalogue) = state.aircraft_profiles() else {
        return;
    };
    let snapshot = state.sim_state.snapshot();
    let folder = snapshot.aircraft_folder.clone().unwrap_or_default();
    let Some(profile) = catalogue.resolve(Some(folder.as_str())) else {
        return;
    };
    let doors = crate::door_core::resolve_manual_page_doors(profile);
    let Some(ops) = state.aircraft_ops() else {
        return;
    };
    for door in doors {
        if let Err(error) = ops.set_door_state(&door.route, &door.control, false).await {
            tracing::warn!(%error, "the door of the aircraft could not be closed");
        }
    }
}

/// Watches the deboarding of GSX until it ends.
///
/// The original watches the deboarding in the background and completes the
/// disembarkation when GSX ends it.
fn monitor_completion(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        let deadline = std::time::Instant::now() + Duration::from_secs(2 * 60 * 60);
        let mut seen_current_cycle = false;
        let mut gsx_unavailable_since: Option<std::time::Instant> = None;
        while std::time::Instant::now() < deadline {
            let phase = state
                .disembarkation()
                .with_offer(|offer| offer.as_ref().map(|current| current.phase.clone()));
            if phase.as_deref() != Some(PHASE_TRIGGERED) {
                return;
            }

            let service = state.gsx();
            if !service.is_connected() || !service.is_gsx_running() {
                let since = *gsx_unavailable_since.get_or_insert(std::time::Instant::now());
                if std::time::Instant::now().duration_since(since) >= Duration::from_secs(3) {
                    fail_offer(
                        &state,
                        "Couatl/GSX stopped during disembarkation. RESET ALL is available to recover the aircraft.",
                    );
                    return;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
            gsx_unavailable_since = None;

            if !state.sim_state.snapshot().connected {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }

            if let Some(reason) = check_reset_current(&state) {
                fail_offer(&state, &reason);
                return;
            }

            if let Some(sample) = read_gsx_lvars(&state).await {
                // The original only reads the sample of the local variables
                // when it is fresh and when it belongs to the cycle of the
                // request.
                let requested_utc = state
                    .disembarkation()
                    .with_offer(|offer| offer.as_ref().map(|current| current.requested_utc));
                let current = sample.is_fresh(SystemTime::now())
                    && requested_utc.is_some_and(|requested| sample.read_at > requested);
                if current {
                    let state_value = sample.deboarding_state.unwrap_or_default();
                    if (4..=5).contains(&state_value) {
                        seen_current_cycle = true;
                    }
                    if seen_current_cycle && state_value == 6 {
                        state.disembarkation().with_offer(|offer| {
                            if let Some(current) = offer.as_mut() {
                                if current.phase == PHASE_TRIGGERED {
                                    current.phase = PHASE_COMPLETING.to_owned();
                                }
                            }
                        });
                        if complete_payload_reset(&state).await.is_ok() {
                            state.disembarkation().with_offer(|offer| {
                                if let Some(current) = offer.as_mut() {
                                    if current.phase == PHASE_COMPLETING {
                                        current.phase = PHASE_COMPLETED.to_owned();
                                    }
                                }
                            });
                        } else {
                            fail_offer(&state, "Payload reset failed.");
                        }
                        return;
                    }
                    if seen_current_cycle && (1..=3).contains(&state_value) {
                        fail_offer(&state, "GSX deboarding ended without completion.");
                        return;
                    }
                }
            }

            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        fail_offer(
            &state,
            "GSX deboarding completion was not observed within two hours.",
        );
    });
}

/// Marks the offer of the disembarkation as failed.
fn fail_offer(state: &AppState, message: &str) {
    state.disembarkation().with_offer(|offer| {
        if let Some(current) = offer.as_mut() {
            if current.phase == PHASE_TRIGGERED || current.phase == PHASE_COMPLETING {
                current.phase = PHASE_FAILED.to_owned();
                current.error = message.to_owned();
            }
        }
    });
}

/// Reads the local variables of GSX.
///
/// The original reads the local variables of GSX in the background and keeps
/// the moment of the reading. The port reads them on demand and keeps the
/// sample for a short time.
async fn read_gsx_lvars(state: &AppState) -> Option<GsxLVarSample> {
    let now = SystemTime::now();
    let cached = state.disembarkation().with_state(|inner| inner.lvar);
    if let Some(sample) = cached {
        if now
            .duration_since(sample.read_at)
            .map(|age| age <= GSX_LVAR_CACHE)
            .unwrap_or(false)
        {
            return Some(sample);
        }
    }

    let ops = state.aircraft_ops()?;
    let deboarding = ops.read_local_variable(GSX_DEBOARDING_STATE).await.ok();
    let menu_timeout = ops.read_local_variable(GSX_MENU_TIMEOUT).await.ok();
    let sample = GsxLVarSample {
        read_at: now,
        deboarding_state: deboarding.map(|value| value.round() as i64),
        menu_timeout_seconds: menu_timeout,
    };
    state
        .disembarkation()
        .with_state(|inner| inner.lvar = Some(sample));
    Some(sample)
}

/// The state of a service of GSX.
fn gsx_service_state(state: &Value, id: &str) -> Option<String> {
    let snapshot = state
        .get("Snapshot")
        .or_else(|| state.get("snapshot"))
        .unwrap_or(state);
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
                .is_some_and(|candidate| candidate.eq_ignore_ascii_case(id))
        })
        .and_then(|service| {
            service
                .get("state")
                .or_else(|| service.get("State"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
}

/// Whether the service of GSX runs.
fn gsx_service_is_in_progress(state: &str) -> bool {
    matches!(
        normalise_gsx_text(state).as_str(),
        "requested" | "allocated" | "performing" | "completing"
    )
}

/// Whether the menu of GSX is shown.
fn menu_is_shown(state: &Value) -> bool {
    crate::gsx::fuel_job::menu_shown(state)
}

/// The entries of the menu of GSX.
fn menu_entries(state: &Value) -> Vec<String> {
    crate::gsx::fuel_job::menu_entries(state)
}

/// Whether the entry of the menu of GSX is disabled.
fn menu_entry_disabled(state: &Value, index: usize) -> bool {
    let menu = state.get("Menu").or_else(|| state.get("menu")).or_else(|| {
        state
            .get("Snapshot")
            .or_else(|| state.get("snapshot"))
            .and_then(|snapshot| snapshot.get("Menu").or_else(|| snapshot.get("menu")))
    });
    let Some(menu) = menu else {
        return false;
    };
    let disabled = menu
        .get("disabled")
        .or_else(|| menu.get("Disabled"))
        .and_then(Value::as_array);
    disabled
        .and_then(|disabled| disabled.get(index))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Whether the menu of GSX asks the operator to choose the position of the
/// aircraft.
fn menu_asks_for_a_position(state: &Value) -> bool {
    if !menu_is_shown(state) {
        return false;
    }
    let entries = menu_entries(state);
    let text = entries.join(" ").to_lowercase();
    let asks = text.contains("select position")
        || text.contains("select from map")
        || text.contains("search parking");
    let exposes_deboarding = entries
        .iter()
        .any(|entry| entry.to_lowercase().contains("deboard"));
    asks && !exposes_deboarding
}

/// Whether the menu of GSX asks the operator how the passengers reach the
/// aircraft.
fn menu_offers_the_access_of_the_passengers(state: &Value) -> bool {
    if !menu_is_shown(state) {
        return false;
    }
    menu_entries(state).iter().any(|entry| {
        let label = normalise_gsx_text(entry);
        label.contains("airplane stairs")
            || label.contains("own airstairs")
            || label.contains("own air stairs")
    })
}

/// The text of GSX without the spaces that it repeats.
fn normalise_gsx_text(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Reads the body of a request as a JSON object.
async fn read_json_object(request: Request) -> Result<Value, String> {
    let body = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .map_err(|_| "The request body is too large.".to_owned())?;
    let text = String::from_utf8_lossy(&body);
    if text.trim().is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(value) if value.is_object() => Ok(value),
        _ => Err("The request body could not be read.".to_owned()),
    }
}

/// A JSON answer with the content type of the original connector.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}
