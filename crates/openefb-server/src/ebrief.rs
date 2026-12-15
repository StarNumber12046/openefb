//! The electronic briefing of the account.
//!
//! The original connector answers the state of the turnaround of the
//! aircraft, the state of the disembarkation and the state of the jetway of
//! the simulator in the routes of the electronic briefing.
//!
//! The source is the decompiled `WebServer.cs` of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::AppState;

/// The phase of a disembarkation that does not run.
const IDLE: &str = "idle";

/// The phase of the security of an aircraft that the connector cannot offer.
const NOT_AVAILABLE: &str = "not_available";

/// The state of the turnaround of the aircraft.
///
/// The original keeps the signature of the state, the number of the changes
/// and the moment of the last change of the phase in static fields, so that
/// the frontend may ask whether the state that it shows is still the state
/// of the connector.
#[derive(Clone)]
pub struct TurnaroundStatus {
    inner: Arc<Mutex<Inner>>,
}

/// The state that the turnaround shares between its routes.
struct Inner {
    /// The signature of the last state.
    signature: String,
    /// The number of the changes of the state.
    revision: i64,
    /// The phase of the last state.
    phase: String,
    /// The moment of the last change of the phase.
    phase_changed_utc: SystemTime,
}

impl Default for TurnaroundStatus {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                signature: String::new(),
                revision: 0,
                phase: String::new(),
                phase_changed_utc: SystemTime::now(),
            })),
        }
    }
}

impl TurnaroundStatus {
    /// Builds a state that knows no change.
    pub fn new() -> Self {
        Self::default()
    }

    /// Notes the signature of the state and answers the revision of the state
    /// and the moment of the last change of the phase.
    fn observe(&self, signature: &str, phase: &str) -> (i64, SystemTime) {
        let Ok(mut inner) = self.inner.lock() else {
            return (0, SystemTime::now());
        };
        if inner.signature != signature {
            inner.signature = signature.to_owned();
            inner.revision += 1;
            if inner.phase != phase {
                inner.phase = phase.to_owned();
                inner.phase_changed_utc = SystemTime::now();
            }
        }
        (inner.revision, inner.phase_changed_utc)
    }
}

/// The response of `GET /efbx/turnaround/status`.
///
/// The original publishes the phase of the turnaround of the aircraft and the
/// two buttons that the operator may press.
pub(crate) async fn turnaround_status(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/turnaround/status");
    }

    let (payload, revision, phase_since) = turnaround(&state);
    json_response(StatusCode::OK, payload, revision, phase_since)
}

/// The state of the turnaround of the aircraft.
///
/// The answer carries the revision of the state and the moment of the last
/// change of the phase, because the original keeps them beside the payload.
fn turnaround(state: &AppState) -> (Value, i64, SystemTime) {
    let simulation = state.sim_state.snapshot();
    let gsx_state = state.gsx().state();
    let snapshot = gsx_state
        .get("Snapshot")
        .or_else(|| gsx_state.get("snapshot"))
        .cloned();

    let departure_phase = gsx_state
        .get("departureProgress")
        .and_then(|value| value.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("UNKNOWN")
        .trim()
        .to_uppercase();
    let couatl_available = state.gsx().is_connected() && state.gsx().is_gsx_running();
    let gsx_menu_shown = menu_shown(&gsx_state, snapshot.as_ref());
    let external_gsx_action =
        couatl_available && (gsx_menu_shown || busy_service(snapshot.as_ref()));

    let job = state.gsx_fuel_job().job();
    let gsx_job_active = job.as_ref().is_some_and(|job| job.active);
    let gsx_job_id = job
        .as_ref()
        .map(|job| job.job_id.clone())
        .unwrap_or_default();
    let gsx_job_phase = job
        .as_ref()
        .map(|job| job.phase.clone())
        .unwrap_or_default();

    let loadsheet = loadsheet_state(&simulation.final_loadsheet);
    let plan_id = loadsheet.plan_id;
    let fuel_ordered = loadsheet.fuel_ordered;
    let final_issued = loadsheet.final_issued;

    let reset_reason = crate::aircraft_context::aircraft_reset_block_reason(&simulation);
    let reset_safe = reset_reason.is_none();
    let reset_reason = reset_reason.unwrap_or_default();

    // The original publishes the offer of the disembarkation of the arrival
    // beside the state of the turnaround.
    let facts = state.disembarkation().facts();
    let arrival_id = facts.id.clone();
    let disembarkation_phase = if facts.id.is_empty() {
        IDLE.to_owned()
    } else {
        facts.phase.clone()
    };
    let disembarkation_error = facts.error.clone();
    let secure_phase = if facts.id.is_empty() {
        NOT_AVAILABLE.to_owned()
    } else {
        facts.secure_phase.clone()
    };

    let disembarkation_owned = matches!(
        disembarkation_phase.as_str(),
        "requesting" | "triggered" | "completing" | "failed"
    );
    let departure_owned = !matches!(
        departure_phase.as_str(),
        "UNKNOWN" | "INACTIVE" | "COMPLETED"
    );
    let gsx_recovery =
        !couatl_available && (gsx_job_active || disembarkation_owned || departure_owned);

    let (phase, owner, left, right) = decide(Decision {
        gsx_recovery,
        reset_safe: &reset_safe,
        reset_reason: &reset_reason,
        disembarkation_phase: &disembarkation_phase,
        disembarkation_error: &disembarkation_error,
        secure_phase: &secure_phase,
        arrival_shutdown_pending: false,
        departure_phase: &departure_phase,
        gsx_job_active,
        fuel_ordered,
        final_issued,
        external_gsx_action,
        connected: simulation.connected,
        on_ground: simulation.location.on_ground,
    });

    let signature = signature_of(
        &phase,
        &owner,
        &arrival_id,
        &disembarkation_phase,
        &secure_phase,
        &gsx_job_id,
        &gsx_job_phase,
        &plan_id,
        fuel_ordered,
        final_issued,
        &departure_phase,
        couatl_available,
        external_gsx_action,
        reset_safe,
        false,
        &left,
        &right,
    );
    let (revision, phase_since) = state.turnaround_status().observe(&signature, &phase);

    let payload = json!({
        "success": true,
        "revision": revision,
        "flightId": if arrival_id.trim().is_empty() { plan_id.clone() } else { arrival_id.clone() },
        "phase": phase,
        "phaseSinceUtc": super::utc::format_utc(Some(phase_since)).unwrap_or_default(),
        "owner": owner,
        "couatl": if couatl_available { "connected" } else { "unavailable" },
        "aircraftSafeForReset": reset_safe,
        "resetBlockReason": reset_reason,
        "disembarkation": {
            "id": arrival_id,
            "phase": disembarkation_phase,
            "error": disembarkation_error,
            "securePhase": secure_phase,
        },
        "actions": {
            "left": left,
            "right": right,
        }
    });

    (payload, revision, phase_since)
}

/// The facts that the decision of the phase of the turnaround uses.
struct Decision<'a> {
    /// Whether the connector recovers a GSX that does not run.
    gsx_recovery: bool,
    /// Whether the aircraft may be reset.
    reset_safe: &'a bool,
    /// The reason why the aircraft may not be reset.
    reset_reason: &'a str,
    /// The phase of the disembarkation.
    disembarkation_phase: &'a str,
    /// The error of the disembarkation.
    disembarkation_error: &'a str,
    /// The phase of the security of the aircraft.
    secure_phase: &'a str,
    /// Whether the arrival waits for the last shutdown.
    arrival_shutdown_pending: bool,
    /// The phase of the departure.
    departure_phase: &'a str,
    /// Whether the job of the refuelling runs.
    gsx_job_active: bool,
    /// Whether the operator ordered the fuel.
    fuel_ordered: bool,
    /// Whether the connector issued the final loadsheet.
    final_issued: bool,
    /// Whether another ground service of GSX runs.
    external_gsx_action: bool,
    /// Whether the simulator is connected.
    connected: bool,
    /// Whether the aircraft stands on the ground.
    on_ground: bool,
}

/// The phase of the turnaround and the two buttons of the operator.
///
/// The original names the phase and the owner of the phase and builds the
/// two buttons in the same order.
fn decide(facts: Decision<'_>) -> (String, String, Value, Value) {
    let reset_button = |all: bool| {
        if all {
            button("reset.all", "RESET ALL", true, 1.0, "")
        } else {
            button(
                "reset.form",
                "RESET [FORM ONLY]",
                true,
                1.0,
                facts.reset_reason,
            )
        }
    };

    if facts.gsx_recovery {
        let left = if *facts.reset_safe {
            button("reset.all", "RESET ALL", true, 1.0, "")
        } else {
            button(
                "reset.form",
                "RESET [FORM ONLY]",
                true,
                1.0,
                facts.reset_reason,
            )
        };
        return (
            "GSX_RECOVERY".to_owned(),
            "recovery".to_owned(),
            left,
            button("", "GSX UNAVAILABLE", false, 0.3, ""),
        );
    }

    if facts.secure_phase == "securing" {
        return (
            "SECURING_AIRCRAFT".to_owned(),
            "arrival".to_owned(),
            button("reset.form", "RESET [FORM ONLY]", true, 1.0, ""),
            button("", "SECURING AIRCRAFT", false, 0.3, ""),
        );
    }

    match facts.disembarkation_phase {
        "completing" => {
            return (
                "DISEMBARK_COMPLETING".to_owned(),
                "arrival".to_owned(),
                button("", "COMPLETING...", false, 0.6, ""),
                button("", "DISEMBARKING", false, 0.3, ""),
            )
        }
        "requesting" | "triggered" => {
            let triggered = facts.disembarkation_phase == "triggered";
            return (
                "DISEMBARKING".to_owned(),
                "arrival".to_owned(),
                button(
                    "disembarkation.complete",
                    "COMPLETE NOW",
                    triggered,
                    if triggered { 1.0 } else { 0.6 },
                    if triggered {
                        ""
                    } else {
                        "Waiting for GSX to accept deboarding"
                    },
                ),
                button("", "DISEMBARKING", false, 0.3, ""),
            );
        }
        "failed" => {
            return (
                "ARRIVAL_ERROR".to_owned(),
                "arrival".to_owned(),
                reset_button(*facts.reset_safe),
                button(
                    "",
                    "DISEMBARKATION FAILED",
                    false,
                    0.3,
                    facts.disembarkation_error,
                ),
            )
        }
        "completed" => {
            let secure_finished =
                facts.secure_phase == "completed" || facts.secure_phase == "declined";
            if !secure_finished {
                let right = if facts.external_gsx_action {
                    button(
                        "",
                        "GSX IN PROGRESS",
                        false,
                        0.3,
                        "Another GSX menu or ground service is active",
                    )
                } else {
                    button(
                        "order",
                        "ORDER",
                        *facts.reset_safe,
                        if *facts.reset_safe { 1.0 } else { 0.3 },
                        facts.reset_reason,
                    )
                };
                return (
                    "ARRIVAL_CLEANUP".to_owned(),
                    "arrival".to_owned(),
                    reset_button(*facts.reset_safe),
                    right,
                );
            }
        }
        "offered" => {
            return (
                "ARRIVAL_READY".to_owned(),
                "arrival".to_owned(),
                reset_button(*facts.reset_safe),
                button(
                    "disembarkation.start",
                    "COMMENCE DISEMBARKATION",
                    true,
                    1.0,
                    "",
                ),
            )
        }
        _ => {}
    }

    if facts.arrival_shutdown_pending {
        return (
            "ARRIVAL_SHUTDOWN".to_owned(),
            "arrival".to_owned(),
            button("reset.form", "RESET [FORM ONLY]", true, 1.0, ""),
            button(
                "",
                "SHUTTING DOWN",
                false,
                0.3,
                "Finalising the arrival before disembarkation",
            ),
        );
    }

    let departure_owned = !matches!(facts.departure_phase, "UNKNOWN" | "INACTIVE" | "COMPLETED");
    if departure_owned {
        let right = match facts.departure_phase {
            "REQUESTED" => button("", "READY MESSAGE SENT", false, 0.3, ""),
            "READY_FOR_PUSH" => button("departure.menu", "OPEN GSX MENU", true, 1.0, ""),
            "AWAITING_ENGINE_START_CONFIRMATION" => {
                button("departure.menu", "OPEN GSX MENU", true, 1.0, "")
            }
            "PUSHBACK_IN_PROGRESS" => {
                button("departure.stop", "PUSHING BACK [STOP HERE]", true, 1.0, "")
            }
            "AWAITING_BRAKE_RELEASE" => button("", "RELEASE PARKING BRAKE", false, 0.3, ""),
            "AWAITING_PARKING_BRAKE" => button("", "AWAITING PARK BRAKE", false, 0.3, ""),
            "FINALISING_PUSHBACK" => button("", "DISCONNECTING TUG", false, 0.3, ""),
            _ => button("", "PREPARING PUSHBACK", false, 0.3, ""),
        };
        return (
            "PUSHBACK".to_owned(),
            "departure".to_owned(),
            button("reset.form", "RESET [FORM ONLY]", true, 1.0, ""),
            right,
        );
    }

    if facts.departure_phase == "COMPLETED" && (!facts.connected || facts.on_ground) {
        return (
            "DEPARTURE_COMPLETED".to_owned(),
            "departure".to_owned(),
            button("reset.form", "RESET [FORM ONLY]", true, 1.0, ""),
            button("", "HAVE A GREAT TRIP", false, 0.3, ""),
        );
    }

    if facts.connected && !facts.on_ground {
        return (
            "IN_FLIGHT".to_owned(),
            "flight".to_owned(),
            button("reset.form", "RESET [FORM ONLY]", true, 1.0, ""),
            button("", "IN FLIGHT", false, 0.3, ""),
        );
    }

    if facts.gsx_job_active || (facts.fuel_ordered && !facts.final_issued) {
        let left = if facts.gsx_job_active {
            button("loading.complete", "COMPLETE NOW", true, 1.0, "")
        } else {
            button("loading.cancel", "CANCEL", true, 1.0, "")
        };
        return (
            "LOADING".to_owned(),
            if facts.gsx_job_active { "gsx" } else { "msfs" }.to_owned(),
            left,
            button("", "IN PROGRESS", false, 0.3, ""),
        );
    }

    if facts.final_issued {
        return (
            "DEPARTURE_READY".to_owned(),
            "departure".to_owned(),
            reset_button(*facts.reset_safe),
            button("departure.choose", "READY TO GO", true, 1.0, ""),
        );
    }

    if facts.external_gsx_action {
        return (
            "EXTERNAL_GSX_BUSY".to_owned(),
            "external_gsx".to_owned(),
            button("reset.form", "RESET [FORM ONLY]", true, 1.0, ""),
            button(
                "",
                "GSX IN PROGRESS",
                false,
                0.3,
                "Another GSX menu or ground service is active",
            ),
        );
    }

    (
        "PREPARING".to_owned(),
        "none".to_owned(),
        reset_button(*facts.reset_safe),
        button(
            "order",
            "ORDER",
            *facts.reset_safe,
            if *facts.reset_safe { 1.0 } else { 0.3 },
            facts.reset_reason,
        ),
    )
}

/// The button of the operator.
fn button(id: &str, label: &str, enabled: bool, opacity: f64, reason: &str) -> Value {
    json!({
        "id": id,
        "label": label,
        "enabled": enabled,
        "opacity": opacity,
        "reason": reason,
    })
}

/// The signature of the state of the turnaround.
///
/// The original hashes the facts of the state, so that the revision of the
/// state only changes when one of them changes.
#[allow(clippy::too_many_arguments)]
fn signature_of(
    phase: &str,
    owner: &str,
    arrival_id: &str,
    disembarkation_phase: &str,
    secure_phase: &str,
    gsx_job_id: &str,
    gsx_job_phase: &str,
    plan_id: &str,
    fuel_ordered: bool,
    final_issued: bool,
    departure_phase: &str,
    couatl_available: bool,
    external_gsx_action: bool,
    reset_safe: bool,
    arrival_shutdown_pending: bool,
    left: &Value,
    right: &Value,
) -> String {
    let source = [
        phase,
        owner,
        arrival_id,
        disembarkation_phase,
        secure_phase,
        gsx_job_id,
        gsx_job_phase,
        plan_id,
        &fuel_ordered.to_string(),
        &final_issued.to_string(),
        departure_phase,
        &couatl_available.to_string(),
        &external_gsx_action.to_string(),
        &reset_safe.to_string(),
        &arrival_shutdown_pending.to_string(),
        &compact(left),
        &compact(right),
    ]
    .join("|");

    let digest = Sha256::digest(source.as_bytes());
    digest.iter().map(|byte| format!("{byte:02X}")).collect()
}

/// The compact form of a document, like the original writes it.
fn compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// The state of the final loadsheet.
///
/// The original keeps the number of the plan, the order of the fuel and the
/// loadsheet that it issued in static fields.
struct Loadsheet {
    /// The number of the plan.
    plan_id: String,
    /// Whether the operator ordered the fuel.
    fuel_ordered: bool,
    /// Whether the connector issued the loadsheet.
    final_issued: bool,
}

/// Reads the state of the final loadsheet of the simulator.
fn loadsheet_state(loadsheet: &Value) -> Loadsheet {
    let plan_id = loadsheet
        .get("PlanId")
        .or_else(|| loadsheet.get("planId"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let fuel_ordered = loadsheet
        .get("FuelOrdered")
        .or_else(|| loadsheet.get("fuelOrdered"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let final_issued = loadsheet
        .get("Snapshot")
        .or_else(|| loadsheet.get("snapshot"))
        .map(|value| !value.is_null())
        .unwrap_or(false);
    Loadsheet {
        plan_id,
        fuel_ordered,
        final_issued,
    }
}

/// Whether GSX shows its menu.
fn menu_shown(gsx_state: &Value, snapshot: Option<&Value>) -> bool {
    let flag = |value: Option<&Value>| value.and_then(Value::as_bool).unwrap_or(false);
    if flag(gsx_state.get("MenuShown")) || flag(gsx_state.get("menuShown")) {
        return true;
    }
    let Some(snapshot) = snapshot else {
        return false;
    };
    flag(snapshot.get("menuShown")) || flag(snapshot.get("MenuShown"))
}

/// Whether another ground service of GSX runs.
///
/// The original ignores the service of the ground power unit, because the
/// operator may run it with the aircraft.
fn busy_service(snapshot: Option<&Value>) -> bool {
    let Some(snapshot) = snapshot else {
        return false;
    };
    let services = snapshot
        .get("services")
        .or_else(|| snapshot.get("Services"))
        .and_then(Value::as_array);
    let Some(services) = services else {
        return false;
    };
    services.iter().any(|service| {
        let id = service
            .get("id")
            .or_else(|| service.get("Id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if id.eq_ignore_ascii_case("GPU") {
            return false;
        }
        let state = service
            .get("state")
            .or_else(|| service.get("State"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        matches!(
            state.as_str(),
            "requested" | "allocated" | "performing" | "completing"
        )
    })
}

/// The response of `POST /efbx/turnaround/action`.
///
/// The original lets the operator press one of the two buttons of the
/// electronic briefing. The route refuses the action when the state of the
/// turnaround changed since the frontend read it, or when the button of the
/// action is not one of the buttons that the connector offers.
pub(crate) async fn turnaround_action(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/turnaround/action");
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(message) => {
            let (payload, _, _) = turnaround(&state);
            return conflict(json!({
                "success": false,
                "error": message,
                "status": payload,
            }));
        }
    };

    // The original reads the revision of the state and refuses the action
    // when the state changed since the frontend read it.
    let revision = body.get("revision").and_then(Value::as_i64).unwrap_or(-1);
    let action = body
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();

    let (payload, current_revision, _) = turnaround(&state);
    if revision != current_revision {
        return conflict(json!({
            "success": false,
            "error": "turnaround_state_changed",
            "status": payload,
        }));
    }

    // The original accepts the action when one of the buttons of the state
    // carries its name and when the button is enabled.
    let authorised = enabled_button(&payload, &action);
    // The original also accepts the decision of the cleanup of the arrival
    // while the arrival waits for it.
    let cleanup_decision = payload
        .get("phase")
        .and_then(Value::as_str)
        .is_some_and(|phase| phase == "ARRIVAL_CLEANUP")
        && matches!(
            action.as_str(),
            "arrival.cleanup.decline" | "arrival.cleanup.secure"
        );
    if !authorised && !cleanup_decision {
        return conflict(json!({
            "success": false,
            "error": "turnaround_action_unavailable",
            "status": payload,
        }));
    }

    if action == "arrival.cleanup.decline" {
        // The original refuses the decision when the disembarkation of the
        // arrival does not wait for it any more.
        if let Err(message) = state.disembarkation().decline_cleanup() {
            let (payload, _, _) = turnaround(&state);
            return conflict(json!({
                "success": false,
                "error": message,
                "status": payload,
            }));
        }
    }

    let (payload, _, _) = turnaround(&state);
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "authorised": true,
            "status": payload,
        }),
        current_revision,
        SystemTime::now(),
    )
}

/// Whether one of the buttons of the state of the turnaround carries the name
/// of the action and is enabled.
fn enabled_button(status: &Value, action: &str) -> bool {
    let Some(actions) = status.get("actions").and_then(Value::as_object) else {
        return false;
    };
    actions.values().any(|button| {
        button
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            && button
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id == action)
    })
}

/// Reads the body of a request as a JSON object.
async fn read_json_object(request: Request) -> Result<Value, String> {
    let body = axum::body::to_bytes(request.into_body(), 64 * 1024)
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

/// A JSON answer with the status of the connector.
fn conflict(value: Value) -> Response {
    let mut response = json_response(StatusCode::CONFLICT, value, 0, SystemTime::now());
    *response.status_mut() = StatusCode::CONFLICT;
    response
}

/// The response of `GET /efbx/msfs/jetway`.
///
/// The original reads the stand of the aircraft out of the facilities of the
/// simulator and the state of the native jetway out of the jetway data of
/// the simulator.
pub(crate) async fn native_jetway_get(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/msfs/jetway");
    }

    let simulation = state.sim_state.snapshot();
    if !simulation.connected {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            jetway_unavailable("simulator_not_connected", None, None),
            0,
            SystemTime::now(),
        );
    }

    let current = resolve_native_jetway_context(&state, &simulation).await;
    let payload = crate::jetway::build_payload(
        current.as_ref(),
        None,
        None,
        None,
        simulation.connected,
        simulation.location.on_ground,
        simulation.location.ground_speed,
    );

    json_response(StatusCode::OK, payload, 0, SystemTime::now())
}

/// The response of `POST /efbx/msfs/jetway`.
///
/// The original asks the simulator to attach or to detach the jetway of the
/// aircraft with the event `TOGGLE_JETWAY`.
pub(crate) async fn native_jetway_post(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/msfs/jetway");
    }

    let direction = direction_of(request).await;
    let direction = direction.trim().to_lowercase();
    if direction != "attach" && direction != "detach" {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_direction",
                "message": "direction must be either attach or detach",
            }),
            0,
            SystemTime::now(),
        );
    }

    // The original keeps one command of the jetway at a time, so that two
    // requests of the frontend cannot move the jetway twice.
    let _guard = crate::jetway::operation_lock().lock().await;

    let simulation = state.sim_state.snapshot();
    if !simulation.connected {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            jetway_unavailable("simulator_not_connected", Some(&direction), Some(false)),
            0,
            SystemTime::now(),
        );
    }

    let current = resolve_native_jetway_context(&state, &simulation).await;
    let Some(current) = current else {
        return json_response(
            StatusCode::CONFLICT,
            crate::jetway::build_payload(
                None,
                Some(false),
                Some(&direction),
                None,
                simulation.connected,
                simulation.location.on_ground,
                simulation.location.ground_speed,
            ),
            0,
            SystemTime::now(),
        );
    };

    let status = current.jetway.status;
    let wants_attached = direction == "attach";
    let payload = |toggled: Option<bool>, reason: Option<&str>| {
        crate::jetway::build_payload(
            Some(&current),
            toggled,
            Some(&direction),
            reason,
            simulation.connected,
            simulation.location.on_ground,
            simulation.location.ground_speed,
        )
    };

    if wants_attached && status == 7 || !wants_attached && status == 0 {
        return json_response(
            StatusCode::OK,
            payload(Some(false), Some("already_in_requested_state")),
            0,
            SystemTime::now(),
        );
    }

    if crate::jetway::is_moving(status) {
        let moving_toward_request = if wants_attached {
            crate::jetway::is_attaching(status)
        } else {
            crate::jetway::is_detaching(status)
        };
        let (code, reason) = if moving_toward_request {
            (
                StatusCode::ACCEPTED,
                "already_moving_toward_requested_state",
            )
        } else {
            (StatusCode::CONFLICT, "moving_opposite_direction")
        };
        return json_response(
            code,
            payload(Some(false), Some(reason)),
            0,
            SystemTime::now(),
        );
    }

    let settled = status == 0 || status == 7;
    if !settled || simulation.location.ground_speed.abs() > crate::jetway::MAXIMUM_GROUND_SPEED {
        let reason = if settled {
            "aircraft_moving"
        } else {
            "jetway_state_unknown"
        };
        return json_response(
            StatusCode::CONFLICT,
            payload(Some(false), Some(reason)),
            0,
            SystemTime::now(),
        );
    }

    let Some(ops) = state.aircraft_ops() else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            payload(Some(false), Some("simconnect_unavailable")),
            0,
            SystemTime::now(),
        );
    };
    if ops.toggle_native_jetway().await.is_err() {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            payload(Some(false), Some("simconnect_unavailable")),
            0,
            SystemTime::now(),
        );
    }

    json_response(
        StatusCode::ACCEPTED,
        payload(Some(true), Some("toggle_requested")),
        0,
        SystemTime::now(),
    )
}

/// Finds the jetway of the stand of the aircraft.
///
/// The original asks for the airport that is closest to the aircraft, reads
/// the parkings of that airport out of the facilities of the simulator, picks
/// the parking that is closest to the aircraft and reads the jetway of that
/// parking out of the jetway data of the simulator.
async fn resolve_native_jetway_context(
    state: &AppState,
    simulation: &crate::sim_state::SimState,
) -> Option<crate::jetway::JetwayContext> {
    let location = &simulation.location;
    if !simulation.connected
        || !location.on_ground
        || !location.latitude.is_finite()
        || !location.longitude.is_finite()
    {
        return None;
    }

    let airports = state.airports.snapshot()?;
    let airport_icao = crate::airports::find_nearest_airport_ident(
        &airports,
        location.latitude,
        location.longitude,
        crate::jetway::MAXIMUM_AIRPORT_DISTANCE_NM,
    );
    if airport_icao.is_empty() {
        return None;
    }

    let ops = state.aircraft_ops()?;
    // The original answers with no parking when the simulator does not report
    // the airport, so a failed read ends the search here.
    let parkings = ops.native_airport_parkings(&airport_icao).await.ok()?;
    let nearest = parkings
        .iter()
        .map(|parking| {
            (
                parking,
                crate::jetway::distance_meters(
                    location.latitude,
                    location.longitude,
                    parking.latitude,
                    parking.longitude,
                ),
            )
        })
        .min_by(|left, right| left.1.total_cmp(&right.1))?;
    if nearest.1 > crate::jetway::MAXIMUM_PARKING_DISTANCE_METERS {
        return None;
    }

    let jetways = ops
        .native_jetways(&airport_icao, &[nearest.0.facility_index])
        .await
        .ok()?;
    let jetway = crate::jetway::pick_jetway(&jetways)?;

    Some(crate::jetway::JetwayContext {
        airport_icao,
        parking: nearest.0.clone(),
        parking_distance_meters: nearest.1,
        jetway: jetway.clone(),
    })
}

/// Reads the direction of the command of the jetway.
async fn direction_of(request: Request) -> String {
    let body = axum::body::to_bytes(request.into_body(), 64 * 1024)
        .await
        .unwrap_or_default();
    serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|payload| {
            payload
                .get("direction")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

/// The answer of the connector when the simulator has no jetway for the
/// aircraft.
fn jetway_unavailable(
    reason: &str,
    requested_direction: Option<&str>,
    toggled: Option<bool>,
) -> Value {
    json!({
        "success": true,
        "available": false,
        "canToggle": false,
        "inMotion": false,
        "state": "unavailable",
        "requestedDirection": requested_direction,
        "toggled": toggled,
        "reason": reason,
    })
}

/// A JSON response with the content type of the original connector.
fn json_response(
    status: StatusCode,
    value: Value,
    revision: i64,
    phase_since: SystemTime,
) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    // The revision and the moment of the phase belong to the payload of the
    // turnaround, so the other routes do not carry them.
    let _ = (revision, phase_since);
    response
}

#[cfg(test)]
mod tests {
    use super::{
        busy_service, button, decide, loadsheet_state, menu_shown, signature_of, Decision,
        TurnaroundStatus,
    };
    use serde_json::json;

    fn facts<'a>(reset_safe: &'a bool, reset_reason: &'a str) -> Decision<'a> {
        Decision {
            gsx_recovery: false,
            reset_safe,
            reset_reason,
            disembarkation_phase: "idle",
            disembarkation_error: "",
            secure_phase: "not_available",
            arrival_shutdown_pending: false,
            departure_phase: "UNKNOWN",
            gsx_job_active: false,
            fuel_ordered: false,
            final_issued: false,
            external_gsx_action: false,
            connected: true,
            on_ground: true,
        }
    }

    #[test]
    fn prepares_the_turnaround_of_an_aircraft_on_the_ground() {
        let reset_safe = true;
        let (phase, owner, left, right) = decide(facts(&reset_safe, ""));
        assert_eq!(phase, "PREPARING");
        assert_eq!(owner, "none");
        assert_eq!(left["id"], json!("reset.all"));
        assert_eq!(right["id"], json!("order"));
        assert_eq!(right["enabled"], json!(true));
    }

    #[test]
    fn refuses_the_reset_of_an_aircraft_that_moves() {
        let reset_safe = false;
        let (phase, _, left, right) = decide(facts(&reset_safe, "The aircraft moves."));
        assert_eq!(phase, "PREPARING");
        assert_eq!(left["id"], json!("reset.form"));
        assert_eq!(left["reason"], json!("The aircraft moves."));
        assert_eq!(right["enabled"], json!(false));
    }

    #[test]
    fn names_the_phase_of_the_aircraft_that_leaves() {
        let reset_safe = true;
        let mut facts = facts(&reset_safe, "");
        facts.connected = true;
        facts.on_ground = false;
        let (phase, owner, _, right) = decide(facts);
        assert_eq!(phase, "IN_FLIGHT");
        assert_eq!(owner, "flight");
        assert_eq!(right["label"], json!("IN FLIGHT"));
    }

    #[test]
    fn recovers_a_gsx_that_does_not_run() {
        let reset_safe = true;
        let mut facts = facts(&reset_safe, "");
        facts.gsx_recovery = true;
        facts.gsx_job_active = true;
        let (phase, owner, _, right) = decide(facts);
        assert_eq!(phase, "GSX_RECOVERY");
        assert_eq!(owner, "recovery");
        assert_eq!(right["label"], json!("GSX UNAVAILABLE"));
    }

    #[test]
    fn reads_the_state_of_the_final_loadsheet() {
        let state = loadsheet_state(&json!({
            "PlanId": "PLAN-1",
            "FuelOrdered": true,
            "Snapshot": { "fuel": 1000 },
        }));
        assert_eq!(state.plan_id, "PLAN-1");
        assert!(state.fuel_ordered);
        assert!(state.final_issued);

        let state = loadsheet_state(&json!({}));
        assert_eq!(state.plan_id, "");
        assert!(!state.fuel_ordered);
        assert!(!state.final_issued);
    }

    #[test]
    fn notices_the_menu_of_gsx() {
        assert!(menu_shown(&json!({ "MenuShown": true }), None));
        assert!(menu_shown(&json!({ "menuShown": true }), None));
        assert!(menu_shown(&json!({}), Some(&json!({ "menuShown": true }))));
        assert!(menu_shown(&json!({}), Some(&json!({ "MenuShown": true }))));
        assert!(!menu_shown(&json!({}), None));
    }

    #[test]
    fn notices_the_other_ground_services_of_gsx() {
        let snapshot = json!({
            "services": [
                { "id": "GPU", "state": "requested" },
                { "id": "fuel", "state": "performing" },
            ]
        });
        assert!(busy_service(Some(&snapshot)));

        let snapshot = json!({
            "services": [
                { "id": "GPU", "state": "requested" },
            ]
        });
        assert!(!busy_service(Some(&snapshot)));
        assert!(!busy_service(None));
    }

    #[test]
    fn counts_the_changes_of_the_state_of_the_turnaround() {
        let status = TurnaroundStatus::new();
        let (revision, _) = status.observe("one", "PREPARING");
        assert_eq!(revision, 1);
        let (revision, _) = status.observe("one", "PREPARING");
        assert_eq!(revision, 1);
        let (revision, _) = status.observe("two", "PUSHBACK");
        assert_eq!(revision, 2);
    }

    #[test]
    fn hashes_the_state_of_the_turnaround() {
        let left = button("reset.all", "RESET ALL", true, 1.0, "");
        let right = button("order", "ORDER", true, 1.0, "");
        let signature = signature_of(
            "PREPARING",
            "none",
            "",
            "idle",
            "not_available",
            "",
            "",
            "",
            false,
            false,
            "UNKNOWN",
            true,
            false,
            true,
            false,
            &left,
            &right,
        );
        assert_eq!(signature.len(), 64);
        assert!(signature
            .chars()
            .all(|character| character.is_ascii_hexdigit()));
    }
}
