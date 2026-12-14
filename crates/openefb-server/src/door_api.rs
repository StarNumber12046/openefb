//! The door and the ground equipment routes of the connector.
//!
//! The original connector answers four routes here: the door that the
//! frontend opens, the external equipment of the PMDG 737, the ground power
//! unit of the aircraft and the state of the doors of the Fenix aircraft.
//!
//! The routes check the identity of the aircraft that the frontend saw
//! before they send a command, so that a command never reaches an aircraft
//! that the frontend did not ask for.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::aircraft_ops::AircraftOps;
use crate::aircraft_profiles::AircraftProfile;
use crate::door_core::{resolve_manual_page_doors, ManualDoor};
use crate::sim_state::SimState;

use super::frontend_api::read_body;
use super::fuel_api::json_response;
use super::AppState;

/// The largest body that the routes accept.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The age at which the last report of the simulator is too old.
///
/// The original refuses a command when the location of the aircraft was
/// not updated for five seconds.
const OPERATION_FRESHNESS: Duration = Duration::from_secs(5);

/// The external equipment that the PMDG 737 can release.
pub const PMDG_EXTERNAL_EQUIPMENT: [&str; 4] = [
    "stairs_forward",
    "stairs_aft",
    "loader_forward",
    "loader_aft",
];

/// The identity of the aircraft that the routes work on.
struct AircraftIdentity {
    /// The title of the loaded aircraft.
    title: String,
    /// The folder of the loaded aircraft.
    folder: String,
    /// The profile of the loaded aircraft.
    profile: Option<AircraftProfile>,
}

/// The response of `POST /efbx/doors/set`.
///
/// The original connector refuses a request without a section and without a
/// boolean open value, refuses a command for an aircraft that is not ready
/// on the ground and refuses a door that its profile cannot operate. It
/// then sends the command to the simulator and answers that it accepted
/// the command.
pub(crate) async fn manual_door_set(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(message) => return conflict(json!({ "success": false, "error": message })),
    };

    // The original requires a boolean open value and a section.
    let open = body.get("open").and_then(Value::as_bool);
    let section = body.get("section").map(json_text).unwrap_or_default();
    let Some(open) = open else {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "A door section and boolean open value are required.",
            }),
        );
    };
    if section.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "A door section and boolean open value are required.",
            }),
        );
    }

    let snapshot = state.sim_state.snapshot();
    let identity = identity_of(&state, &snapshot);
    if !sim_operation_data_ready(&state, &snapshot)
        || !snapshot.location.on_ground
        || body.get("aircraftTitle").map(json_text).as_deref() != Some(identity.title.as_str())
        || !body
            .get("aircraftFolder")
            .map(json_text)
            .is_some_and(|folder| folder.eq_ignore_ascii_case(&identity.folder))
    {
        return conflict(json!({
            "success": false,
            "error": "Aircraft changed or is not ready on the ground. Refresh and try again.",
        }));
    }

    let Some(profile) = identity.profile.as_ref() else {
        return conflict(json!({
            "success": false,
            "error": "This door has no supported control mapping.",
        }));
    };
    let doors = resolve_manual_page_doors(profile);
    let Some(door) = doors.iter().find(|door| door.id() == section) else {
        return conflict(json!({
            "success": false,
            "error": "This door has no supported control mapping.",
        }));
    };

    // The original refuses a door that another command is still operating.
    if !state
        .busy_doors
        .lock()
        .map(|mut busy| busy.insert(door.section_index))
        .unwrap_or(false)
    {
        return conflict(json!({
            "success": false,
            "error": "This door is currently being operated. Try again when it has finished.",
        }));
    }

    let command_id = state.next_manual_door_command_id();
    spawn_door_operation(&state, door.clone(), open, command_id);

    let mut response = json_response(json!({
        "success": true,
        "accepted": true,
        "completed": false,
        "commandId": command_id,
        "section": door.id(),
        "open": open,
    }));
    *response.status_mut() = StatusCode::ACCEPTED;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The response of `POST /efbx/doors/equipment/release`.
///
/// The original connector releases the stairs and the loader of the PMDG
/// 737 through its CDU. It refuses an item that it does not know, an
/// aircraft that is not the PMDG 737 and an item that is already queued.
pub(crate) async fn pmdg_external_equipment_release(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(message) => return conflict(json!({ "success": false, "error": message })),
    };

    let equipment = body.get("equipment").map(json_text).unwrap_or_default();
    if !PMDG_EXTERNAL_EQUIPMENT.contains(&equipment.as_str()) {
        return conflict(json!({
            "success": false,
            "error": "Unknown external equipment item.",
        }));
    }

    let snapshot = state.sim_state.snapshot();
    let identity = identity_of(&state, &snapshot);
    let door_route = identity
        .profile
        .as_ref()
        .map(|profile| profile.door_route().to_owned())
        .unwrap_or_default();
    if !sim_operation_data_ready(&state, &snapshot)
        || !snapshot.location.on_ground
        || door_route != "pmdg_737_lvar"
        || body.get("aircraftTitle").map(json_text).as_deref() != Some(identity.title.as_str())
        || !body
            .get("aircraftFolder")
            .map(json_text)
            .is_some_and(|folder| folder.eq_ignore_ascii_case(&identity.folder))
    {
        return conflict(json!({
            "success": false,
            "error": "The PMDG 737 is not ready or has changed. Refresh and try again.",
        }));
    }

    // The original refuses an item that another request already queued.
    if !state
        .pending_equipment
        .lock()
        .map(|mut pending| pending.insert(equipment.clone()))
        .unwrap_or(false)
    {
        return conflict(json!({
            "success": false,
            "error": "That item is already queued for release.",
        }));
    }

    let result = match state.aircraft_ops() {
        Some(ops) => ops.release_external_equipment(&equipment).await,
        None => Err("SimConnect is not connected.".to_owned()),
    };
    if let Ok(mut pending) = state.pending_equipment.lock() {
        pending.remove(&equipment);
    }

    match result {
        Ok(()) => json_response(json!({
            "success": true,
            "equipment": equipment,
        })),
        Err(message) => conflict(json!({
            "success": false,
            "error": message,
        })),
    }
}

/// The response of `POST /efbx/ground-equipment/gpu`.
///
/// The original connector switches the ground power unit through the
/// adapter of the aircraft: the CDU of the PMDG 737, the GraphQL service of
/// the Fenix aircraft, the electronic flight bag of the iFly 737 MAX or a
/// local variable of the simulator.
pub(crate) async fn profile_gpu_set(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(message) => return conflict(json!({ "success": false, "error": message })),
    };

    // The original requires a boolean value.
    let Some(connected) = body.get("connected").and_then(Value::as_bool) else {
        return conflict(json!({
            "success": false,
            "error": "connected must be true or false.",
        }));
    };

    let snapshot = state.sim_state.snapshot();
    let identity = identity_of(&state, &snapshot);
    let route = identity
        .profile
        .as_ref()
        .map(|profile| profile.ground_equipment_route())
        .unwrap_or_default();
    let monitor = identity
        .profile
        .as_ref()
        .and_then(|profile| profile.ground_equipment_gpu_monitor());
    let pmdg = route == "pmdg_737_cdu";
    let fenix = route == "fenix_graphql";
    let ifly = route == "ifly_737max_efb";

    if !sim_operation_data_ready(&state, &snapshot)
        || !snapshot.location.on_ground
        || (!pmdg && monitor.is_none())
        || body.get("aircraftTitle").map(json_text).as_deref() != Some(identity.title.as_str())
        || !body
            .get("aircraftFolder")
            .map(json_text)
            .is_some_and(|folder| folder.eq_ignore_ascii_case(&identity.folder))
    {
        return conflict(json!({
            "success": false,
            "error": "The aircraft GPU control is unavailable or the aircraft has changed. Refresh and try again.",
        }));
    }

    if pmdg {
        // The original refuses the command when the CDU of the aircraft is
        // busy and sends the command in the background otherwise.
        let acquired = state
            .pmdg_cdu_busy
            .lock()
            .map(|mut busy| {
                if *busy {
                    false
                } else {
                    *busy = true;
                    true
                }
            })
            .unwrap_or(false);
        if !acquired {
            return conflict(json!({
                "success": false,
                "error": "PMDG CDU is busy.",
            }));
        }
        let ops = state.aircraft_ops();
        spawn_gpu_operation(ops, "pmdg_737_cdu", connected, state.pmdg_cdu_busy.clone());
        return accepted(json!({
            "success": true,
            "accepted": true,
            "connected": connected,
            "provider": "pmdg_737_cdu",
        }));
    }

    if fenix {
        // The original waits for the answer of the GraphQL service before
        // it accepts the command.
        let result = match state.fenix.as_ref() {
            Some(client) => client.set_gpu(connected).await,
            None => Err("The simulator of the Fenix aircraft is not running.".to_owned()),
        };
        if let Err(message) = result {
            return conflict(json!({
                "success": false,
                "error": message,
            }));
        }
        return accepted(json!({
            "success": true,
            "accepted": true,
            "connected": connected,
            "provider": "fenix_graphql",
        }));
    }

    if ifly {
        // The original drives the electronic flight bag of the aircraft and
        // waits for its answer.
        let result = match state.aircraft_ops() {
            Some(ops) => ops.set_ifly_gpu(connected).await,
            None => Err("SimConnect is not connected.".to_owned()),
        };
        if let Err(message) = result {
            return conflict(json!({
                "success": false,
                "error": message,
            }));
        }
        return accepted(json!({
            "success": true,
            "accepted": true,
            "connected": connected,
            "provider": "ifly_737max_efb",
        }));
    }

    // The generic adapter writes the local variable of the simulator.
    let monitor = monitor.expect("the monitor of the ground power unit");
    let value = monitor.value_for(connected);
    let ops = state.aircraft_ops();
    let result = match ops {
        Some(ops) => {
            let first = ops.set_local_variable(&monitor.lvar, value).await;
            match (first, monitor.second_lvar.as_deref()) {
                (Ok(()), Some(second)) => ops.set_local_variable(second, value).await,
                (result, _) => result,
            }
        }
        None => Err("SimConnect is not connected.".to_owned()),
    };
    if let Err(message) = result {
        return conflict(json!({
            "success": false,
            "error": message,
        }));
    }

    accepted(json!({
        "success": true,
        "accepted": true,
        "connected": connected,
        "monitor": monitor.lvar,
        "value": value,
    }))
}

/// The response of `GET /efbx/doors/fenix/state`.
///
/// The original connector reads the state of the doors of the Fenix
/// aircraft through its GraphQL service. It answers with the fraction of
/// every door that the aircraft reports.
pub(crate) async fn fenix_door_states(State(state): State<AppState>, method: Method) -> Response {
    let mut response = if method != Method::GET {
        error_response(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({
                "success": false,
                "error": "get_required",
            }),
        )
    } else {
        let snapshot = state.sim_state.snapshot();
        let identity = identity_of(&state, &snapshot);
        let route = identity
            .profile
            .as_ref()
            .map(|profile| profile.door_route().to_owned())
            .unwrap_or_default();
        if route != "fenix_graphql"
            || !sim_operation_data_ready(&state, &snapshot)
            || !snapshot.connected
        {
            error_response(
                StatusCode::CONFLICT,
                json!({
                    "success": false,
                    "error": "fenix_not_ready",
                }),
            )
        } else {
            match state.fenix.as_ref() {
                Some(client) => {
                    match client.door_fractions().await {
                        Ok(fractions) => {
                            let mut document = serde_json::Map::new();
                            for (key, fraction) in fractions {
                                document.insert(
                                    key,
                                    match fraction {
                                        Some(value) => json!(value),
                                        None => Value::Null,
                                    },
                                );
                            }
                            json_response(json!({
                                "success": true,
                                "aircraftTitle": identity.title,
                                "aircraftFolder": identity.folder,
                                "fractions": Value::Object(document),
                            }))
                        }
                        Err(error) => {
                            tracing::warn!("the state of the doors of the Fenix aircraft is unavailable: {error}");
                            error_response(
                                StatusCode::SERVICE_UNAVAILABLE,
                                json!({
                                    "success": false,
                                    "error": "fenix_door_states_unavailable",
                                }),
                            )
                        }
                    }
                }
                None => error_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    json!({
                        "success": false,
                        "error": "fenix_door_states_unavailable",
                    }),
                ),
            }
        }
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Sends the command of a door to the simulator.
///
/// The original sends the command in the background and answers that it
/// accepted the command. The answer of the command only reaches the log of
/// the connector.
fn spawn_door_operation(state: &AppState, door: ManualDoor, open: bool, command_id: i64) {
    let ops = state.aircraft_ops();
    let fenix = state.fenix.clone();
    let busy = state.busy_doors.clone();
    let section = door.section_index;
    tokio::spawn(async move {
        let result = match door.route.as_str() {
            "fenix_graphql" => match fenix {
                Some(client) => client.set_door(&door.control.data_ref, open).await,
                None => Err("The simulator of the Fenix aircraft is not running.".to_owned()),
            },
            _ => match ops {
                Some(ops) => ops.set_door_state(&door.route, &door.control, open).await,
                None => Err("SimConnect is not connected.".to_owned()),
            },
        };
        match result {
            Ok(()) => tracing::info!(
                command_id,
                section = door.id(),
                open,
                "the door command was sent to the simulator"
            ),
            Err(error) => tracing::warn!(
                command_id,
                section = door.id(),
                "the door command failed: {error}"
            ),
        }
        if let Ok(mut busy) = busy.lock() {
            busy.remove(&section);
        }
    });
}

/// Sends the command of the ground power unit to the simulator.
///
/// The original sends the command of the PMDG 737 in the background and
/// answers that it accepted the command.
fn spawn_gpu_operation(
    ops: Option<Arc<dyn AircraftOps>>,
    provider: &'static str,
    connected: bool,
    cdu_busy: Arc<std::sync::Mutex<bool>>,
) {
    tokio::spawn(async move {
        let result = match ops {
            Some(ops) => ops.set_pmdg_gpu(connected).await,
            None => Err("SimConnect is not connected.".to_owned()),
        };
        if let Err(error) = result {
            tracing::warn!("the ground power command of the {provider} adapter failed: {error}");
        }
        if let Ok(mut busy) = cdu_busy.lock() {
            *busy = false;
        }
    });
}

/// The identity of the loaded aircraft.
fn identity_of(state: &AppState, snapshot: &SimState) -> AircraftIdentity {
    let title = snapshot.title.clone().unwrap_or_default();
    let folder = snapshot.aircraft_folder.clone().unwrap_or_default();
    let profile = state
        .aircraft_profiles()
        .and_then(|catalogue| catalogue.resolve(Some(folder.as_str())).cloned());
    AircraftIdentity {
        title,
        folder,
        profile,
    }
}

/// Whether the simulator is ready for a command.
///
/// The original requires that the SimConnect session is established, that
/// the simulator runs, that the location is connected and that the last
/// report of the aircraft is not older than five seconds.
fn sim_operation_data_ready(state: &AppState, snapshot: &SimState) -> bool {
    snapshot.connected
        && snapshot.running
        && state.aircraft_ops().is_some()
        && snapshot
            .updated_at
            .and_then(|updated| SystemTime::now().duration_since(updated).ok())
            .is_some_and(|age| age <= OPERATION_FRESHNESS)
}

/// Reads the body of a request as a JSON object.
///
/// The original reads the whole body and parses it as a JSON object. An
/// empty body is an empty object and a body that is not a JSON object
/// raises an error.
async fn read_json_object(request: Request) -> Result<Value, String> {
    let body = read_body(request, MAX_BODY_BYTES)
        .await
        .map_err(|_| "The request body is too large.".to_owned())?;
    let text = String::from_utf8_lossy(&body);
    // The original reads the body with a reader that detects the byte
    // order mark of the document.
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim().is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(object)) => Ok(Value::Object(object)),
        Ok(_) => Err("The request body must be a JSON object.".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

/// The text of a value of the body.
///
/// The original reads the values of the body with `ToString()`, so a
/// number becomes its text and a missing value becomes an empty string.
pub(crate) fn json_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A response that accepts a command.
fn accepted(value: Value) -> Response {
    let mut response = json_response(value);
    *response.status_mut() = StatusCode::ACCEPTED;
    response
}

/// The answer of the connector when a door command fails.
///
/// The original answers every failure of the door routes with the message
/// of the exception and the status 409.
fn conflict(value: Value) -> Response {
    error_response(StatusCode::CONFLICT, value)
}

/// A JSON response with a status code.
fn error_response(status: StatusCode, value: Value) -> Response {
    let mut response = json_response(value);
    *response.status_mut() = status;
    response
}
