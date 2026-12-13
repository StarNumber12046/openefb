//! The routes of GSX.
//!
//! The original connector answers the routes of the menu and the commands of
//! GSX with the answer of the Remote API v2 of Couatl. The port keeps the
//! same answers and the same status codes.

use axum::extract::{ConnectInfo, Extension, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::frontend_api::read_body;
use crate::fuel_api::json_response;
use crate::gsx::addons::set_ui_verbosity;
use crate::gsx::fuel_job::read_order;
use crate::gsx::operator_logo::logo;
use crate::gsx::stands;
use crate::gsx::worker;
use crate::AppState;

/// The largest body that the routes accept.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The answer of `GET /efbx/gsx/v2/state`.
///
/// The original starts the client of GSX and writes the state of the session
/// with the names of the fields of its structure.
pub(crate) async fn gsx_state(State(state): State<AppState>) -> Response {
    state.gsx().ensure_started();
    json_response(state.gsx().state())
}

/// The answer of `POST /efbx/gsx/v2/command`.
///
/// The original refuses a command without a verb, sends the command to GSX
/// and answers with the result of the command.
pub(crate) async fn gsx_command(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(message) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                    "detail": message,
                }),
            );
        }
    };

    let verb = body
        .get("verb")
        .map(json_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if verb.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "missing_verb",
            }),
        );
    }

    let args = body.get("args").filter(|args| args.is_object()).cloned();

    // The original prepares the departure of the aircraft before it asks GSX
    // to push it back.
    let departure = is_departure_command(&verb, args.as_ref());
    if departure {
        if let Err(error) = prepare_departure(&state).await {
            return error_response(
                StatusCode::CONFLICT,
                json!({
                    "success": false,
                    "error": error,
                    "detail": error,
                }),
            );
        }
    }

    let result = state.gsx().send_command(&verb, args).await;
    if departure && result.success {
        // The original notes that GSX accepted the departure.
        state.gsx().departure().mark_requested();
    }
    command_response(result)
}

/// Whether the command asks GSX to push the aircraft back.
///
/// The original reads the service of the arguments of the command.
fn is_departure_command(verb: &str, args: Option<&Value>) -> bool {
    verb.eq_ignore_ascii_case("service.trigger")
        && args
            .and_then(|args| args.get("service"))
            .and_then(Value::as_str)
            .is_some_and(|service| service.eq_ignore_ascii_case("Departure"))
}

/// Prepares the departure of the aircraft.
///
/// The original removes the ground power unit and the chocks of the aircraft
/// before it asks GSX to push it back, so that the tug does not drive away
/// with the equipment of the aircraft still connected. It also asks GSX for
/// a fresh state, because the service of the departure may have changed
/// while the operator waited.
async fn prepare_departure(state: &AppState) -> Result<(), String> {
    let rule = ground_equipment_rule(state);

    if rule.is_some() && !departure_is_ready(state) {
        return Err(
            "GSX is no longer ready for departure. Please wait until it is available again."
                .to_owned(),
        );
    }

    if let Some(rule) = rule {
        prepare_ground_equipment_for_departure(state, &rule).await?;
    }

    // The original asks GSX for a fresh state before it sends the command.
    state.gsx().refresh_snapshot().await?;

    if !departure_is_ready(state) {
        return Err(
            "GSX departure is no longer available. The departure command was not sent.".to_owned(),
        );
    }
    Ok(())
}

/// Whether GSX may push the aircraft back.
///
/// The original needs the session with GSX, the service of the departure and
/// the permission of the service to start it.
fn departure_is_ready(state: &AppState) -> bool {
    let gsx = state.gsx();
    if !gsx.is_connected() || !gsx.is_gsx_running() {
        return false;
    }
    let snapshot = gsx.snapshot();
    crate::gsx::protocol::find_service(snapshot.as_ref(), "Departure")
        .and_then(|service| {
            service
                .get("canTrigger")
                .or_else(|| service.get("CanTrigger"))
                .cloned()
        })
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

/// The rule of the ground equipment of the loaded aircraft.
///
/// The original reads the rule from the profile of the aircraft and adds the
/// name of the profile as its label.
fn ground_equipment_rule(state: &AppState) -> Option<Value> {
    let snapshot = state.sim_state.snapshot();
    let folder = snapshot.aircraft_folder.clone().unwrap_or_default();
    let profile = state
        .aircraft_profiles()
        .and_then(|catalogue| catalogue.resolve(Some(folder.as_str())).cloned())?;
    let mut rule = profile.ground_equipment.clone()?;
    if let Some(object) = rule.as_object_mut() {
        object.insert("label".to_owned(), Value::String(profile.name.clone()));
    }
    Some(rule)
}

/// Removes the ground equipment of the aircraft before the departure.
///
/// The original knows three routes of the aircraft: the local variables of
/// the simulator, the service of the Fenix aircraft and the flight bag of
/// the iFly aircraft.
async fn prepare_ground_equipment_for_departure(
    state: &AppState,
    rule: &Value,
) -> Result<(), String> {
    let route = rule
        .get("route")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    match route.as_str() {
        "" => Ok(()),
        "fenix_graphql" => prepare_fenix_ground_equipment_for_departure().await,
        "lvars" => prepare_lvar_ground_equipment_for_departure(state, rule).await,
        // The original drives the CDU of the PMDG 737 and the flight bag of
        // the iFly 737 MAX. Both adapters belong to the aircraft milestone
        // of the port, so the departure waits for them.
        "pmdg_737_cdu" => Err(
            "The CDU of the PMDG 737 is not available. GSX departure was not requested.".to_owned(),
        ),
        "ifly_737max_efb" => Err(
            "Could not remove the iFly MAX chocks and GPU. GSX departure was not requested. The electronic flight bag of the iFly 737 MAX is not available."
                .to_owned(),
        ),
        other => Err(format!("Unknown ground equipment route: {other}")),
    }
}

/// Removes the ground equipment of the Fenix aircraft.
///
/// The original writes the ground power unit and the chocks of the aircraft
/// through the service of the Fenix aircraft.
async fn prepare_fenix_ground_equipment_for_departure() -> Result<(), String> {
    const MUTATION: &str = "\nmutation EfbxPrepareDeparture {\n  dataRef {\n    gpu: writeBool(name: \"groundservice.groundpower\", value: false)\n    chocks: writeBool(name: \"fenix.efb.chocks\", value: false)\n  }\n}";
    let client = crate::fenix::FenixClient::new();
    match client.send(MUTATION, json!({})).await {
        Ok(_) => Ok(()),
        Err(error) => Err(format!(
            "Could not remove the Fenix chocks and ground power unit. GSX departure was not requested. {error}"
        )),
    }
}

/// Removes the ground equipment of the aircraft through its local variables.
///
/// The original writes every action of the departure of the profile of the
/// aircraft to the simulator.
async fn prepare_lvar_ground_equipment_for_departure(
    state: &AppState,
    rule: &Value,
) -> Result<(), String> {
    let actions = rule
        .get("departureActions")
        .and_then(Value::as_array)
        .filter(|actions| !actions.is_empty())
        .ok_or_else(|| "The ground equipment route has no departureActions.".to_owned())?;

    let mut writes = Vec::new();
    for action in actions {
        if !action.is_object() {
            return Err("Ground equipment actions must be objects.".to_owned());
        }
        let name = action
            .get("lvar")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let value = action.get("value").and_then(Value::as_f64);
        let valid = is_ground_equipment_lvar(&name) && value.is_some_and(|value| value.is_finite());
        if !valid {
            return Err(format!("Invalid ground equipment LVAR action: {name}"));
        }
        writes.push((name, value.unwrap_or_default()));
    }

    let Some(ops) = state.aircraft_ops() else {
        return Err(
            "Could not write ground equipment LVARs. GSX departure was not requested. SimConnect is not connected."
                .to_owned(),
        );
    };
    for (name, value) in writes {
        if let Err(error) = ops.set_local_variable(&name, value).await {
            return Err(format!(
                "Could not write ground equipment LVARs. GSX departure was not requested. {error}"
            ));
        }
    }
    Ok(())
}

/// Whether the name of a local variable of the ground equipment is valid.
///
/// The original accepts the names that begin with `L:` and that carry only
/// the letters, the digits and the marks of the simulator.
fn is_ground_equipment_lvar(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("L:") else {
        return false;
    };
    !rest.is_empty()
        && rest
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_:.-".contains(character))
}

/// The answer of `POST /efbx/gsx/v2/menu`.
///
/// The original maps the action of the body to a verb of the menu of GSX.
pub(crate) async fn gsx_menu(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(message) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                    "detail": message,
                }),
            );
        }
    };

    let action = body
        .get("action")
        .map(json_text)
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let verb = match action.as_str() {
        "close" => "menu.close",
        "toggle" => "menu.toggle",
        "home" => "menu.home",
        _ => "menu.open",
    };

    let result = state.gsx().send_command(verb, None).await;
    command_response(result)
}

/// The answer of `POST /efbx/gsx/v2/menu/pick`.
///
/// The original accepts the index of the entry as a number or as a document
/// with the field `index`.
pub(crate) async fn gsx_menu_pick(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match read_body(request, MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                    "detail": "The GSX menu choice was not valid JSON.",
                }),
            );
        }
    };
    let text = String::from_utf8_lossy(&body);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let text = text.trim();

    let index = if text.starts_with('{') {
        match serde_json::from_str::<Value>(text) {
            Ok(document) => document.get("index").and_then(Value::as_i64).unwrap_or(-1),
            Err(error) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_json",
                        "detail": error.to_string(),
                    }),
                );
            }
        }
    } else {
        text.parse::<i64>().unwrap_or(-1)
    };

    if index < 0 {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_index",
            }),
        );
    }

    // The original watches the choice of the operator, because the choice of
    // "Complete Now" ends the refuelling of the aircraft at once.
    let service = state.gsx();
    let state_document = service.state();
    let entries = crate::gsx::fuel_job::menu_entries(&state_document);
    let title = crate::gsx::fuel_job::normalise_fuel_text(&crate::gsx::fuel_job::menu_title(
        &state_document,
    ));
    let chosen = entries
        .get(index as usize)
        .map(|entry| crate::gsx::fuel_job::normalise_fuel_text(entry))
        .unwrap_or_default();
    let completes_now = chosen.contains("complete now");
    let service_name = menu_service(&title);

    let result = service
        .send_command("menu.pick", Some(json!({ "index": index })))
        .await;

    if result.success && completes_now {
        let store = state.gsx_fuel_job();
        store.update(|job| {
            if job.active && service_name == "Refueling" && !job.instant_fuel_completed {
                job.user_fuel_complete_now = true;
                job.completion_triggered = true;
                job.complete_now_pressed = true;
            }
        });
    }

    // The original notes that the operator chose the direction of the
    // pushback, so that the frontend of efbX knows that the aircraft waits
    // for the release of the parking brake.
    if result.success && title == "select pushback direction" {
        let gsx = state.gsx();
        let snapshot = gsx.snapshot();
        let ground_speed = state.sim_state.snapshot().location.ground_speed;
        gsx.departure().mark_direction_selected(
            gsx.is_connected(),
            snapshot.as_ref(),
            ground_speed,
        );
    }

    command_response(result)
}

/// The service of the menu of GSX.
///
/// The original reads the service from the title of the menu of GSX.
fn menu_service(title: &str) -> &'static str {
    if title.contains("deboard") {
        ""
    } else if title.contains("refuel") {
        "Refueling"
    } else if title.contains("boarding") {
        "Boarding"
    } else {
        ""
    }
}

/// The answer of `POST /efbx/gsx/v2/refuel`.
///
/// The original asks GSX to start the service of the refuelling.
pub(crate) async fn gsx_refuel(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let result = state
        .gsx()
        .send_command("service.trigger", Some(json!({ "service": "Refueling" })))
        .await;
    command_response(result)
}

/// The answer of `POST /efbx/gsx/fuel/order`.
///
/// The original creates the job of the refuelling, starts the task that
/// drives GSX and answers with the state of the job.
pub(crate) async fn gsx_fuel_order(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    // The original asks for the profile of the aircraft before it reads the
    // body, so that an aircraft that eBrief does not know never starts an
    // order.
    let routes = crate::fuel_api::aircraft_routes(&state);
    if !routes.supported {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": "gsx_fuel_order_failed",
                "detail": "This aircraft is not supported by eBrief, or its aircraft folder has not been identified yet.",
            }),
        );
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(message) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                    "detail": message,
                }),
            );
        }
    };

    let mut order = match read_order(&body) {
        Ok(order) => order,
        Err(error) => {
            return error_response(
                StatusCode::from_u16(error.status).unwrap_or(StatusCode::BAD_REQUEST),
                json!({
                    "success": false,
                    "error": error.error,
                    "detail": error.detail,
                }),
            );
        }
    };

    // The original resolves the route of the fuel adapter of the aircraft
    // and asks GSX to fill the tanks when the aircraft lets it.
    order.gsx_final_fuel_route = routes.fuel_route.to_owned();
    order.gsx_refuel_rate_kg_per_minute = routes.gsx_refuel_rate_kg_per_minute;
    order.gsx_controls_fuel_to_full = routes.fuel_route == "inibuilds_a350_setfuel";

    // The original refuses the order of GSX when the fuel of the A350 runs
    // in the connector, because both would fill the tanks at once.
    if order.gsx_controls_fuel_to_full
        && state
            .fueling_active()
            .load(std::sync::atomic::Ordering::Acquire)
    {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "aircraft_fueling_active",
                "detail": "Stop the current efbX fuel load before starting GSX-controlled A350 refuelling.",
            }),
        );
    }

    order.start_fuel_kg = state
        .aircraft_ops()
        .map(|ops| {
            ops.fuel_tanks()
                .iter()
                .map(|tank| tank.level_kg.max(0.0))
                .sum()
        })
        .unwrap_or(0.0);
    state
        .gsx()
        .set_default_refueling(order.gsx_controls_fuel_to_full);

    let store = state.gsx_fuel_job();
    let job = match store.start(order) {
        Ok(job) => job,
        Err(error) => {
            return error_response(
                StatusCode::from_u16(error.status).unwrap_or(StatusCode::CONFLICT),
                json!({
                    "success": false,
                    "error": error.error,
                    "detail": error.detail,
                }),
            );
        }
    };

    let worker_state = state.clone();
    let job_id = job.job_id.clone();
    tokio::spawn(async move {
        worker::run(worker_state, job_id).await;
    });

    json_response(store.status_payload())
}

/// The answer of `GET /efbx/gsx/fuel/status`.
///
/// The original answers with the state of the job of the refuelling.
pub(crate) async fn gsx_fuel_status(State(state): State<AppState>) -> Response {
    json_response(state.gsx_fuel_job().status_payload())
}

/// The answer of `POST /efbx/gsx/fuel/abort`.
///
/// The original stops the refuelling of GSX when the job still runs and the
/// service of GSX waits for the order.
pub(crate) async fn gsx_fuel_abort(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let requested_job_id = match read_json_object(request).await {
        Ok(body) => body
            .get("jobId")
            .map(json_text)
            .unwrap_or_default()
            .trim()
            .to_owned(),
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                    "detail": "The GSX abort request was not valid JSON.",
                }),
            );
        }
    };

    let service = state.gsx();
    let store = state.gsx_fuel_job();
    let live_refueling = crate::gsx::fuel_job::refueling_service(&service.state());
    let live_state = live_refueling
        .as_ref()
        .and_then(|service| service.get("state"))
        .and_then(|value| value.as_str())
        .map(crate::gsx::fuel_job::normalise_fuel_text);

    if !service.is_connected()
        || !service.is_gsx_running()
        || live_state.as_deref() != Some("requested")
    {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "gsx_abort_unavailable",
                "detail": "GSX refueling is no longer in an abortable dispatch stage.",
            }),
        );
    }

    let Some(job) = store.job() else {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "no_active_gsx_fuel_job",
                "detail": "There is no active GSX refuel request to abort.",
            }),
        );
    };

    if !requested_job_id.is_empty() && requested_job_id != job.job_id {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "gsx_job_changed",
                "detail": "A newer GSX fuel request has replaced this one.",
            }),
        );
    }

    if !crate::gsx::fuel_job::abort_available(&job) {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "gsx_abort_unavailable",
                "detail": "The GSX job has moved to another stage or is already aborting.",
            }),
        );
    }

    let aborted_job_id = job.job_id.clone();
    store.request_cancel();
    store.update(|job| {
        job.active = true;
        job.phase = "aborting_gsx".to_owned();
        job.status_text = "Aborting GSX refuel".to_owned();
        job.error = String::new();
        job.menu_title = String::new();
        job.menu_entries = Vec::new();
    });

    match crate::gsx::worker::abort_refueling(&service).await {
        Ok(()) => {
            store.update(|job| {
                job.active = false;
                job.phase = "aborted".to_owned();
                job.status_text = "Refueling Aborted Successfully".to_owned();
                job.error = String::new();
                job.menu_title = String::new();
                job.menu_entries = Vec::new();
            });
            json_response(json!({
                "success": true,
                "active": false,
                "jobId": aborted_job_id,
                "phase": "aborted",
            }))
        }
        Err(detail) => {
            store.update(|job| {
                job.active = true;
                job.phase = "abort_failed".to_owned();
                job.status_text = "GSX abort failed - try again".to_owned();
                job.error = String::new();
            });
            error_response(
                StatusCode::BAD_GATEWAY,
                json!({
                    "success": false,
                    "error": "gsx_abort_failed",
                    "detail": detail,
                    "active": true,
                    "jobId": aborted_job_id,
                    "phase": "abort_failed",
                }),
            )
        }
    }
}

/// The answer of `POST /efbx/gsx/order/cancel`.
///
/// The original hands the operation of the refuelling back to eBrief when
/// the operator asks for it.
pub(crate) async fn gsx_order_cancel(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match read_json_object(request).await {
        Ok(body) => body,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "detail": "Invalid Complete Now request.",
                }),
            );
        }
    };
    let job_id = body
        .get("jobId")
        .map(json_text)
        .unwrap_or_default()
        .trim()
        .to_owned();

    let store = state.gsx_fuel_job();
    let Some(job) = store.job() else {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "detail": "The eBrief job is unavailable or already completing.",
            }),
        );
    };
    if !job.active || job.job_id != job_id {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "detail": "The eBrief job is unavailable or already completing.",
            }),
        );
    }

    let worker_state = state.clone();
    let identifier = job.job_id.clone();
    tokio::spawn(async move {
        worker::run(worker_state, identifier).await;
    });

    store.update(|job| {
        job.complete_now_pressed = true;
        job.phase = "finishing_instant".to_owned();
        job.status_text = "Stopping eBrief-owned GSX services before Instant loading".to_owned();
        job.error = String::new();
    });
    store.request_cancel();

    json_response(store.status_payload())
}

/// The answer of `GET /efbx/gsx/setmessageverbosity`.
///
/// The original writes the verbosity of the menu of GSX into the addons file
/// of Couatl and answers with the result of the write.
pub(crate) async fn gsx_set_message_verbosity(
    State(_state): State<AppState>,
    method: Method,
    uri: axum::http::Uri,
) -> Response {
    if method != Method::GET {
        return StatusCode::NOT_FOUND.into_response();
    }

    let query = uri.query().unwrap_or_default();
    let raw = ["value", "verbosity", "ui_verbosity"]
        .iter()
        .find_map(|name| {
            query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| percent_decode(value))
        })
        .unwrap_or_else(|| "2".to_owned());

    let Ok(requested) = raw.parse::<i32>() else {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "Success": false,
                "Error": format!("Invalid message verbosity value: '{raw}'"),
                "AllowedValues": [ 0, 1, 2 ],
            }),
        );
    };

    let result = set_ui_verbosity(requested);
    let status = if result["Success"] == json!(true) {
        StatusCode::OK
    } else if result["Exists"] == json!(false) {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::BAD_REQUEST
    };
    error_response(status, result)
}

/// The answer of `GET /efbx/gsx/fuel/operator-logo`.
///
/// The original answers with the picture of the fuel truck of the operator
/// that the Addon Manager of GSX keeps in its folder of textures.
pub(crate) async fn gsx_fuel_operator_logo(
    State(_state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return StatusCode::NOT_FOUND.into_response();
    }

    let query = query.unwrap_or_default();
    let operator = ["operator", "name", "op"]
        .iter()
        .find_map(|name| {
            query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| percent_decode(value))
        })
        .unwrap_or_default();

    if operator.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "The operator of the fuel truck is missing.",
            }),
        );
    }

    let Some(bytes) = logo(&operator) else {
        return error_response(
            StatusCode::NOT_FOUND,
            json!({
                "success": false,
                "error": "The picture of the fuel operator was not found.",
            }),
        );
    };

    (
        StatusCode::OK,
        [
            ("content-type", "image/png"),
            ("x-content-type-options", "nosniff"),
            ("cache-control", "no-cache"),
        ],
        bytes,
    )
        .into_response()
}

/// The answer of `GET /efbx/gsx/stands`.
///
/// The original answers with the parking places that GSX publishes.
pub(crate) async fn gsx_stands(State(state): State<AppState>) -> Response {
    let service = state.gsx();
    service.ensure_started();
    let (status, document) = stands::payload(
        service.is_connected(),
        service.is_gsx_running(),
        &service.last_error(),
        service.hello().as_ref(),
        service.snapshot().as_ref(),
    );
    error_response(
        StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
        document,
    )
}

/// The answer of `GET /efbx/gsx/stand-route-manual-offer`.
///
/// The original offers the manual of the route when the operator asks for a
/// stand that the route does not know.
pub(crate) async fn gsx_stand_route_manual_offer(
    State(_state): State<AppState>,
    method: Method,
) -> Response {
    if method != Method::GET {
        return StatusCode::NOT_FOUND.into_response();
    }
    (
        StatusCode::OK,
        [("cache-control", "no-store")],
        serde_json::to_string(&json!({ "offer": false })).unwrap_or_default(),
    )
        .into_response()
}

/// The answer of `GET /efbx/gsx/timeout-health`.
///
/// The original answers with the state of the watch of the operation of GSX.
pub(crate) async fn gsx_timeout_health(State(state): State<AppState>) -> Response {
    let payload = state
        .gsx_timeout_health()
        .payload(state.settings_path().as_deref(), true);
    json_response(payload)
}

/// The answer of `POST /efbx/gsx/timeout-health/keep-waiting`.
///
/// The original lets the operator wait longer when GSX does not change.
pub(crate) async fn gsx_timeout_health_keep_waiting(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = read_json_object(request).await.unwrap_or(Value::Null);
    let job_id = body
        .get("jobId")
        .map(json_text)
        .unwrap_or_default()
        .trim()
        .to_owned();

    let health = state.gsx_timeout_health();
    if !health.keep_waiting(&job_id) {
        return error_response(
            StatusCode::CONFLICT,
            health.payload(state.settings_path().as_deref(), true),
        );
    }

    json_response(health.payload(state.settings_path().as_deref(), true))
}

/// The answer of `POST /efbx/gsx/restart-couatl`.
///
/// The original restarts the scripting engine of GSX and lets the boot
/// supervisor of GSX start it again.
pub(crate) async fn gsx_restart_couatl(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    if !same_origin_request(&headers, connect_info.as_ref()) {
        return error_response(
            StatusCode::FORBIDDEN,
            json!({
                "success": false,
                "error": "local_ui_or_loopback_required",
            }),
        );
    }

    let gate = state.gsx_restart_gate();
    let Ok(_guard) = gate.try_lock() else {
        let error = crate::gsx::restart::RestartError::already_in_progress();
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": error.error,
            }),
        );
    };

    match crate::gsx::restart::restart().await {
        Ok((status, document)) => error_response(
            StatusCode::from_u16(status).unwrap_or(StatusCode::ACCEPTED),
            document,
        ),
        Err(error) => error_response(
            StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            json!({
                "success": false,
                "error": error.error,
                "detail": error.detail,
            }),
        ),
    }
}

/// The answer of `POST /gsx/setpax`.
///
/// The original writes the number of the passengers into the variable of GSX
/// that the fuel truck reads.
pub(crate) async fn gsx_set_pax(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = read_body(request, MAX_BODY_BYTES).await.unwrap_or_default();
    let text = String::from_utf8_lossy(&body);
    let text = text.trim();

    let count = if let Ok(number) = text.parse::<i64>() {
        Some(number)
    } else {
        serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|document| document.get("count").and_then(Value::as_i64))
    };

    let Some(count) = count else {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "Success": false,
                "Error": "Missing or invalid passenger count.",
            }),
        );
    };
    let count = count.max(0);

    let Some(ops) = state.aircraft_ops() else {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "Success": false,
                "Error": "SimConnect is not connected.",
            }),
        );
    };
    if let Err(error) = ops
        .set_local_variable("L:FSDT_GSX_NUMPASSENGERS", count as f64)
        .await
    {
        return error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "Success": false,
                "Error": error,
            }),
        );
    }

    json_response(json!({
        "Success": true,
        "PassengerCount": count,
        "LVar": "L:FSDT_GSX_NUMPASSENGERS",
    }))
}

/// The answer of `POST /efbx/gsx/v2/msfs-departure-handover`.
///
/// The original hands the departure of the aircraft over to the simulator
/// when GSX does not push the aircraft back.
pub(crate) async fn gsx_msfs_departure_handover(
    State(state): State<AppState>,
    method: Method,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let sim = state.sim_state.snapshot();
    if !sim.connected || !sim.location.on_ground {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "The aircraft must be connected and on the ground.",
                "status": state.turnaround_payload(),
            }),
        );
    }

    let turnaround = state.gsx_turnaround();
    if turnaround.phase() != crate::gsx::turnaround::Phase::DepartureCompleted {
        if turnaround.phase() != crate::gsx::turnaround::Phase::DepartureReady {
            return error_response(
                StatusCode::CONFLICT,
                json!({
                    "success": false,
                    "error": "The aircraft is no longer ready for departure.",
                    "status": state.turnaround_payload(),
                }),
            );
        }
        turnaround.mark_departure_completed("efbx-msfs-pushback-handover");
        // The original notes that the aircraft left the stand without GSX.
        state
            .gsx()
            .departure()
            .mark_non_gsx_completed("efbx-msfs-pushback-handover");
    }

    json_response(json!({
        "success": true,
        "status": state.turnaround_payload(),
    }))
}

/// The answer of `POST /efbx/gsx/v2/self-manoeuvring-departure`.
///
/// The original confirms the departure of an aircraft that leaves the stand
/// on its own.
pub(crate) async fn gsx_self_manoeuvring_departure(
    State(state): State<AppState>,
    method: Method,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let sim = state.sim_state.snapshot();
    if !sim.connected || !sim.location.on_ground {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "The aircraft must be connected and on the ground.",
                "status": state.turnaround_payload(),
            }),
        );
    }

    // The original refuses the confirmation when the stand of GSX does not
    // say that the aircraft leaves the stand on its own.
    if !current_stand_is_self_manoeuvring(&state) {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "The current stand is no longer marked as no pushback.",
                "status": state.turnaround_payload(),
            }),
        );
    }

    let turnaround = state.gsx_turnaround();
    if turnaround.phase() == crate::gsx::turnaround::Phase::DepartureCompleted {
        return json_response(json!({
            "success": true,
            "status": state.turnaround_payload(),
        }));
    }
    if turnaround.phase() != crate::gsx::turnaround::Phase::DepartureReady {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "The aircraft is no longer ready for departure.",
                "status": state.turnaround_payload(),
            }),
        );
    }

    // The original removes the ground equipment of the aircraft before it
    // confirms the departure, when the profile of the aircraft knows how.
    let rule = ground_equipment_rule(&state);
    let automatic_removal = is_automatic_departure_equipment_removal(rule.as_ref());
    if automatic_removal {
        if let Some(rule) = rule.as_ref() {
            if let Err(error) = prepare_ground_equipment_for_departure(&state, rule).await {
                return error_response(
                    StatusCode::CONFLICT,
                    json!({
                        "success": false,
                        "error": error,
                        "status": state.turnaround_payload(),
                    }),
                );
            }
        }
    }

    // The original checks the stand again, because the equipment of the
    // aircraft was removed while the operator waited.
    if !current_stand_is_self_manoeuvring(&state) {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "The current stand changed while preparing departure.",
                "status": state.turnaround_payload(),
            }),
        );
    }

    turnaround.mark_departure_completed("efbx-self-manoeuvring-stand-confirmed");
    // The original notes that the aircraft left the stand without GSX.
    state
        .gsx()
        .departure()
        .mark_non_gsx_completed("efbx-self-manoeuvring-stand-confirmed");
    json_response(json!({
        "success": true,
        "automaticRemoval": automatic_removal,
        "status": state.turnaround_payload(),
    }))
}

/// Whether the stand of GSX says that the aircraft leaves on its own.
///
/// The original reads the properties of the gate of GSX and accepts the
/// stand when one of them says that the aircraft needs no pushback.
fn current_stand_is_self_manoeuvring(state: &AppState) -> bool {
    let gsx = state.gsx();
    if !gsx.is_connected() || !gsx.is_gsx_running() {
        return false;
    }
    let snapshot = gsx.snapshot();
    let properties = snapshot
        .as_ref()
        .and_then(|snapshot| {
            snapshot
                .get("gateProperties")
                .or_else(|| snapshot.get("GateProperties"))
        })
        .and_then(Value::as_array);
    properties.is_some_and(|properties| {
        properties
            .iter()
            .filter_map(Value::as_str)
            .any(|property| normalise_gate_property(property).eq_ignore_ascii_case("no pushback"))
    })
}

/// Normalises a property of the gate of GSX.
///
/// The original replaces every run of spaces, underscores and dashes with one
/// space before it compares the property.
fn normalise_gate_property(property: &str) -> String {
    let mut result = String::with_capacity(property.len());
    let mut pending_space = false;
    for character in property.trim().chars() {
        if character.is_whitespace() || character == '_' || character == '-' {
            pending_space = true;
            continue;
        }
        if pending_space && !result.is_empty() {
            result.push(' ');
        }
        pending_space = false;
        result.push(character);
    }
    result
}

/// Whether the profile of the aircraft removes the ground equipment itself.
///
/// The original removes the ground equipment before the departure for the
/// routes that it knows.
fn is_automatic_departure_equipment_removal(rule: Option<&Value>) -> bool {
    let route = rule
        .and_then(|rule| rule.get("route"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    matches!(
        route.as_str(),
        "fenix_graphql" | "lvars" | "pmdg_737_cdu" | "ifly_737max_efb"
    )
}

/// The answer of `GET /efbx/gsx/v2/departure-equipment`.
///
/// The original tells the frontend of efbX whether it removes the ground
/// equipment of the aircraft itself and what it tells the operator before it
/// asks GSX to push the aircraft back.
pub(crate) async fn gsx_departure_equipment(State(state): State<AppState>) -> Response {
    let rule = ground_equipment_rule(&state);
    let route = rule
        .as_ref()
        .and_then(|rule| rule.get("route"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let automatic_removal = is_automatic_departure_equipment_removal(rule.as_ref());
    let self_manoeuvring = current_stand_is_self_manoeuvring(&state);
    let confirmation = if !automatic_removal {
        String::new()
    } else {
        rule.as_ref()
            .and_then(|rule| rule.get("departureConfirmation"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if route == "fenix_graphql" {
                    "This will remove ground power, chocks and call the GSX pushback tug."
                        .to_owned()
                } else {
                    "This will remove the configured ground equipment and call the GSX pushback tug."
                        .to_owned()
                }
            })
    };

    json_response(json!({
        "automaticRemoval": automatic_removal,
        "selfManoeuvring": self_manoeuvring,
        "confirmationMessage": confirmation,
    }))
}

/// The answer of a command of GSX.
///
/// The original answers with the status of the session when the command
/// failed.
fn command_response(result: crate::gsx::protocol::CommandResult) -> Response {
    let status = if result.success {
        StatusCode::OK
    } else if result.connected {
        StatusCode::CONFLICT
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    error_response(status, result.to_json())
}

/// Reads the body of a request as a JSON object.
///
/// The original reads the whole body and parses it as a JSON object. An empty
/// body is an empty object and a body that is not a JSON document is an
/// error.
async fn read_json_object(request: Request) -> Result<Value, String> {
    let body = read_body(request, MAX_BODY_BYTES)
        .await
        .map_err(|_| "The request body is too large.".to_owned())?;
    let text = String::from_utf8_lossy(&body);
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
/// The original reads the values of the body with `ToString()`, so a number
/// becomes its text and a missing value becomes an empty string.
fn json_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A JSON response with a status code.
fn error_response(status: StatusCode, value: Value) -> Response {
    let mut response = json_response(value);
    *response.status_mut() = status;
    response
}

/// Whether the request comes from the user interface of efbX or from the
/// loopback interface.
///
/// The original accepts a request with an origin that names the host of the
/// connector and a request without an origin that comes from the loopback
/// interface.
fn same_origin_request(
    headers: &HeaderMap,
    connect_info: Option<&Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> bool {
    let origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !origin.trim().is_empty() {
        let Ok(uri) = origin.parse::<axum::http::Uri>() else {
            return false;
        };
        let scheme = uri.scheme_str().unwrap_or_default();
        if scheme != "http" && scheme != "https" {
            return false;
        }
        let host = uri.host().unwrap_or_default();
        return host.eq_ignore_ascii_case("localhost")
            || host.eq_ignore_ascii_case("127.0.0.1")
            || host.eq_ignore_ascii_case("[::1]");
    }
    connect_info
        .map(|Extension(ConnectInfo(address))| address.ip().is_loopback())
        .unwrap_or(false)
}

/// Decodes the percent escapes of a query of the original.
///
/// The original reads the query with the parser of the listener, which
/// decodes the percent escapes of the values.
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = &value[index + 1..index + 3];
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        decoded.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        decoded.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::{percent_decode, same_origin_request};
    use axum::http::HeaderMap;

    #[test]
    fn decodes_the_escapes_of_a_query() {
        assert_eq!(percent_decode("2"), "2");
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("a+b"), "a b");
    }

    #[test]
    fn refuses_a_request_of_another_origin() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::ORIGIN,
            "https://example.com".parse().expect("the origin"),
        );
        assert!(!same_origin_request(&headers, None));
    }

    #[test]
    fn accepts_a_request_of_the_connector() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::ORIGIN,
            "http://localhost:35810".parse().expect("the origin"),
        );
        assert!(same_origin_request(&headers, None));
    }
}
