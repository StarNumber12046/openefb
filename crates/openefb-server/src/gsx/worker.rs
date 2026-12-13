//! The worker of the refuelling of GSX.
//!
//! The original connector drives the refuelling of GSX in a task of its own.
//! The task asks GSX to refuel the aircraft, follows the state of the
//! service of GSX, fills the tanks of the aircraft when GSX asks it to and
//! reports every change to the frontend.
//!
//! The port keeps the same phases, the same commands and the same order of
//! the steps.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{json, Value};

use crate::AppState;

use super::client::GsxService;
use super::fuel_job::{
    find_menu_entry_index, first_status_line, menu_entries, menu_title, normalise_fuel_text,
    read_path, refueling_service, update_phase, wants_aircraft_fuel, FuelJobStore,
};
use super::timeout_health::TimeoutHealth;

/// The time that the worker waits between two readings of the state.
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// The time that the worker waits for GSX to accept the order.
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(10);

/// The amount of fuel that the original forgives before it says that the
/// aircraft reached the target of the order.
const FUEL_TOLERANCE_KG: f64 = 35.0;

/// Runs the refuelling of GSX for a job.
///
/// The original asks GSX to refuel the aircraft and then follows the state
/// of the service until it finishes.
pub async fn run(state: AppState, job_id: String) {
    let service = state.gsx();
    let store = state.gsx_fuel_job();
    let health = state.gsx_timeout_health();

    health.begin(
        &job_id,
        "GSX order started",
        "Waiting for the first connector health sample.",
    );

    let Some(job) = store.job() else {
        return;
    };
    let gsx_controls_fuel = job.gsx_controls_fuel_to_full;

    update_phase(&store, "preparing_gsx", &job.status_text);
    update_phase(&store, "requesting_gsx", "Requesting GSX refuelling");

    let trigger = service
        .send_command("service.trigger", Some(json!({ "service": "Refueling" })))
        .await;
    if !trigger.success {
        let detail = if trigger.error.trim().is_empty() {
            "GSX did not accept the refuel request.".to_owned()
        } else {
            trigger.error.clone()
        };
        fail_job(&store, &health, &job_id, &detail);
        return;
    }

    store.update(|job| {
        job.ebrief_refueling_owned = true;
    });

    // The original waits for GSX to accept the request and starts the
    // recovery through the menu of GSX when it does not.
    let mut accepted = false;
    let deadline = tokio::time::Instant::now() + ACCEPT_TIMEOUT;
    while tokio::time::Instant::now() < deadline {
        if store.cancel_requested() {
            return;
        }
        // The original asks GSX for a new state before it reads the state of
        // the service, because the state of GSX changes between two answers.
        let _ = service.refresh_state().await;
        let state_document = service.state();
        let refueling = refueling_service(&state_document);
        let service_state = refueling
            .as_ref()
            .and_then(|service| service.get("state"))
            .and_then(Value::as_str)
            .map(normalise_fuel_text)
            .unwrap_or_default();
        if service_state != "requested" {
            accepted = true;
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    if !accepted {
        // The original tries to start the refuelling through the menu of GSX
        // before it gives up.
        if start_through_menu(&service).await {
            accepted = true;
        }
    }

    if !accepted {
        fail_job(
            &store,
            &health,
            &job_id,
            "GSX did not start refueling within 10 seconds of accepting the request.",
        );
        return;
    }

    update_phase(&store, "truck_enroute", "Dispatcher calling fuel agent...");

    // The original follows the service of GSX until it finishes and reports
    // every change of its state.
    loop {
        if store.cancel_requested() {
            return;
        }

        let _ = service.refresh_state().await;
        let state_document = service.state();
        let refueling = refueling_service(&state_document);
        let entries = menu_entries(&state_document);
        let title = menu_title(&state_document);
        store.update(|job| {
            job.menu_title = title.clone();
            job.menu_entries = entries.clone();
        });

        let service_state = refueling
            .as_ref()
            .and_then(|service| service.get("state"))
            .and_then(Value::as_str)
            .map(normalise_fuel_text)
            .unwrap_or_default();
        let status_text = first_status_line(
            refueling
                .as_ref()
                .and_then(|service| service.get("statusText").or_else(|| service.get("status")))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let status_normalised = normalise_fuel_text(&status_text);
        let detail_phase = normalise_fuel_text(
            refueling
                .as_ref()
                .and_then(|service| read_path(service, &["detail", "phase"]))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let message_text = normalise_fuel_text(
            read_path(&state_document, &["Message", "text"])
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );

        // The original ends the job when GSX says that the refuelling was
        // aborted.
        if status_normalised.contains("aborted") || message_text.contains("aborted") {
            complete_job(
                &store,
                &health,
                &job_id,
                "aborted",
                "Refueling Aborted Successfully",
            );
            return;
        }

        if service_state == "completing" || service_state == "completed" {
            store.update(|job| {
                job.completion_triggered = true;
            });
        }

        if gsx_controls_fuel {
            // The aircraft of iniBuilds lets GSX fill the tanks, so eBrief
            // only follows the state of GSX.
            if service_state == "completed" {
                complete_job(&store, &health, &job_id, "completed", "");
                return;
            }
            if entries.iter().any(|entry| !entry.trim().is_empty()) {
                update_phase(&store, "awaiting_choice", "GSX Needs a Choice");
            } else if service_state == "requested" {
                update_phase(
                    &store,
                    "truck_enroute",
                    if status_text.trim().is_empty() {
                        "Fuel Truck is on its way"
                    } else {
                        &status_text
                    },
                );
            } else if service_state == "performing" || service_state == "completing" {
                update_phase(
                    &store,
                    "gsx_refuel_active",
                    if status_text.trim().is_empty() {
                        "GSX refuel in progress"
                    } else {
                        &status_text
                    },
                );
            }
            tokio::time::sleep(POLL_INTERVAL).await;
            continue;
        }

        // The original fills the tanks of the aircraft at once when the
        // operator asks for it or when GSX says that it ends the refuelling.
        let instant_fuel_completed = store
            .job()
            .map(|job| job.instant_fuel_completed)
            .unwrap_or(false);
        if !instant_fuel_completed
            && (store
                .job()
                .map(|job| job.user_fuel_complete_now)
                .unwrap_or(false)
                || service_state == "completing"
                || service_state == "completed")
            && (fueling_active(&state) || !has_reached_target(&state, &store, &job_id))
        {
            if let Err(detail) = finish_aircraft_fuel_instantly(&state, &store, &job_id).await {
                fail_job(&store, &health, &job_id, &detail);
                return;
            }
        }

        if service_state == "completed" {
            if fueling_active(&state) {
                update_phase(
                    &store,
                    "waiting_for_aircraft_fuel",
                    "GSX refuelling complete - finishing aircraft fuel load",
                );
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            complete_job(&store, &health, &job_id, "completed", "");
            return;
        }

        let fuel_set_triggered = store
            .job()
            .map(|job| job.fuel_set_triggered)
            .unwrap_or(false);
        let custom_menu_selected = store
            .job()
            .map(|job| job.custom_fuel_menu_selected)
            .unwrap_or(false);

        // The original chooses the entry of the menu of GSX that asks for the
        // custom refuelling, before it waits for the tanker of GSX.
        let custom_index =
            find_menu_entry_index(&entries, "custom refueling using default fuel menu");
        if let Some(index) = custom_index {
            if !custom_menu_selected && !fuel_set_triggered {
                update_phase(
                    &store,
                    "selecting_custom_refuel",
                    "Selecting GSX custom refuelling",
                );
                store.update(|job| {
                    job.custom_fuel_menu_selected = true;
                });
                let choice = service
                    .send_command("menu.pick", Some(json!({ "index": index })))
                    .await;
                if !choice.success {
                    fail_job(
                        &store,
                        &health,
                        &job_id,
                        &format!(
                            "GSX custom-refuel choice could not be confirmed: {}",
                            choice.error
                        ),
                    );
                    return;
                }
                update_phase(
                    &store,
                    "waiting_for_truck",
                    "Waiting for GSX tanker to request aircraft fuel",
                );
            }
        } else if wants_aircraft_fuel(&detail_phase, &status_normalised)
            && service_state == "performing"
            && !fuel_set_triggered
        {
            update_phase(&store, "truck_ready", "GSX requested aircraft fuel");
            if let Err(detail) = trigger_aircraft_fuel(&state, &store, &job_id, false).await {
                fail_job(&store, &health, &job_id, &detail);
                return;
            }
        } else if entries.iter().any(|entry| !entry.trim().is_empty()) {
            update_phase(&store, "awaiting_choice", "GSX Needs a Choice");
        } else if fuel_set_triggered {
            if fueling_active(&state) {
                update_phase(&store, "fueling_aircraft", "Refueling");
            } else {
                let completion_triggered = store
                    .job()
                    .map(|job| job.completion_triggered)
                    .unwrap_or(false);
                if !completion_triggered && has_reached_target(&state, &store, &job_id) {
                    if let Err(detail) = complete_in_gsx(&service, &store, &job_id).await {
                        fail_job(&store, &health, &job_id, &detail);
                        return;
                    }
                }
            }
        } else if service_state == "requested" {
            update_phase(
                &store,
                "truck_enroute",
                if status_text.trim().is_empty() {
                    "Fuel Truck is on its way"
                } else {
                    &status_text
                },
            );
        } else if service_state == "performing" || service_state == "completing" {
            update_phase(
                &store,
                "gsx_refuel_active",
                if status_text.trim().is_empty() {
                    "GSX refuel in progress"
                } else {
                    &status_text
                },
            );
        }

        health.progress(
            "The refuelling of GSX runs.",
            &format!("The service of GSX is in the state '{service_state}'."),
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Fills the tanks of the aircraft through the route of the fuel.
///
/// The original asks the route of the fuel of the connector to fill the
/// tanks of the aircraft, so that both the order of GSX and the order of
/// the operator use the same code.
async fn trigger_aircraft_fuel(
    state: &AppState,
    store: &FuelJobStore,
    job_id: &str,
    instant: bool,
) -> Result<(), String> {
    let Some(job) = store.job() else {
        return Err("The GSX fuel order is unavailable.".to_owned());
    };
    if !instant && (job.gsx_controls_fuel_to_full || job.fuel_set_triggered) {
        return Ok(());
    }

    store.update(|job| {
        job.fuel_set_triggered = true;
        job.phase = "starting_aircraft_fuel".to_owned();
        job.status_text = "Fuel Truck is in position".to_owned();
    });

    let duration_seconds = if instant {
        0
    } else {
        calculate_duration_seconds(state, &job)?
    };

    let mut payload = json!({
        "totalKg": job.target_fuel_kg,
        "method": if instant { "instant" } else { "progressive" },
        "methodNumber": if instant { 1 } else { 2 },
        "durationSeconds": duration_seconds,
        "gsxManaged": true,
        "gsxJobId": job_id,
    });
    if !job.request_id.trim().is_empty() {
        payload["request_id"] = json!(job.request_id);
        payload["requestId"] = json!(job.request_id);
    }
    if !job.pmdg_manual_fuel_units.trim().is_empty() {
        payload["PmdgManualFuelUnits"] = json!(job.pmdg_manual_fuel_units);
        payload["pmdgManualFuelUnits"] = json!(job.pmdg_manual_fuel_units);
    }

    match crate::fuel_api::apply_fuel_order(state, &payload).await {
        Ok(document) => {
            if document.get("success").and_then(Value::as_bool) != Some(true) {
                return Err(format!(
                    "Aircraft fuel request failed: {}",
                    serde_json::to_string(&document).unwrap_or_default()
                ));
            }
            update_phase(store, "fueling_aircraft", "Refueling");
            Ok(())
        }
        Err(failure) => Err(format!(
            "Aircraft fuel request failed: {}",
            serde_json::to_string(&failure.body).unwrap_or_default()
        )),
    }
}

/// Fills the tanks of the aircraft at once.
///
/// The original stops the order of the fuel that runs and fills the tanks at
/// once when the operator asks for it.
async fn finish_aircraft_fuel_instantly(
    state: &AppState,
    store: &FuelJobStore,
    job_id: &str,
) -> Result<(), String> {
    update_phase(
        store,
        "setting_final_fuel",
        "Completing aircraft refuelling instantly",
    );
    trigger_aircraft_fuel(state, store, job_id, true).await?;
    store.update(|job| {
        job.user_fuel_complete_now = false;
        job.instant_fuel_completed = true;
    });
    Ok(())
}

/// The time that the refuelling of the aircraft takes.
///
/// The original computes the time from the rate of the profile of the
/// aircraft and from the acceleration of GSX.
fn calculate_duration_seconds(
    state: &AppState,
    job: &super::fuel_job::FuelJob,
) -> Result<i64, String> {
    let rate = job.gsx_refuel_rate_kg_per_minute;
    if !rate.is_finite() || rate <= 0.0 {
        return Err("The aircraft profile does not define a valid GSX refuel rate.".to_owned());
    }
    let acceleration = refueling_acceleration(state);
    let uplift = (job.target_fuel_kg - job.start_fuel_kg).max(0.0);
    let rounded = (uplift / rate / acceleration * 60.0).round();
    let mut duration = rounded.max(1.0) as i64;

    // The original limits the time of the PMDG 737, because its adapter
    // writes the tanks in small steps.
    if job.gsx_final_fuel_route == "pmdg_737" {
        let cap = ((uplift / 200.0).floor() as i64).max(1) * 6;
        duration = duration.min(cap);
    }
    Ok(duration)
}

/// The acceleration of the refuelling of GSX.
///
/// The original reads the acceleration from the settings of the session of
/// GSX and uses one when the settings do not name it.
fn refueling_acceleration(state: &AppState) -> f64 {
    let Some(snapshot) = state.gsx().snapshot() else {
        return 1.0;
    };
    let Some(settings) = snapshot.get("settings") else {
        return 1.0;
    };
    let mut acceleration = 1.0;
    visit_settings(settings, &mut |key, value| {
        if key == "refueling_time_acceleration" && value.is_finite() && value > 0.0 {
            acceleration = value;
        }
    });
    acceleration
}

/// Visits every field of the settings of GSX.
///
/// The original walks through the fields of the settings of GSX, because
/// they live in objects that name their key and their value.
fn visit_settings(value: &Value, visit: &mut impl FnMut(&str, f64)) {
    match value {
        Value::Object(fields) => {
            if let (Some(key), Some(number)) = (
                fields.get("key").and_then(Value::as_str),
                fields.get("value").and_then(Value::as_f64),
            ) {
                visit(key, number);
            }
            for field in fields.values() {
                visit_settings(field, visit);
            }
        }
        Value::Array(fields) => {
            for field in fields {
                visit_settings(field, visit);
            }
        }
        _ => {}
    }
}

/// Whether the fuel of the aircraft runs in the connector.
fn fueling_active(state: &AppState) -> bool {
    state.fueling_active().load(Ordering::Acquire)
}

/// Whether the aircraft reached the amount of fuel of the order.
///
/// The original forgives 35 kilograms before it says that the aircraft
/// reached the target.
fn has_reached_target(state: &AppState, store: &FuelJobStore, job_id: &str) -> bool {
    let Some(job) = store.job() else {
        return false;
    };
    if job.job_id != job_id {
        return false;
    }
    let Some(ops) = state.aircraft_ops() else {
        return false;
    };
    let tanks = ops.fuel_tanks();
    let current = tanks.iter().map(|tank| tank.level_kg.max(0.0)).sum::<f64>();
    let capacity = tanks
        .iter()
        .map(|tank| tank.capacity_kg.max(0.0))
        .sum::<f64>();
    let required_uplift = (job.target_fuel_kg - job.start_fuel_kg).max(0.0);
    let delivered = (current - job.start_fuel_kg).max(0.0);
    let physically_full = capacity > 0.0 && current >= capacity - FUEL_TOLERANCE_KG;
    required_uplift <= 0.0
        || delivered >= required_uplift - FUEL_TOLERANCE_KG
        || current >= job.target_fuel_kg - FUEL_TOLERANCE_KG
        || physically_full
}

/// Starts the refuelling through the menu of GSX.
///
/// The original uses the menu of GSX when the direct command does not start
/// the service.
async fn start_through_menu(service: &GsxService) -> bool {
    let closed = service.send_command("menu.close", None).await;
    if !closed.success {
        return false;
    }
    tokio::time::sleep(Duration::from_millis(700)).await;
    let opened = service.send_command("menu.open", None).await;
    if !opened.success {
        return false;
    }
    let Some(index) = wait_for_menu_entry(service, "refueling", Duration::from_secs(15)).await
    else {
        return false;
    };
    let picked = service
        .send_command("menu.pick", Some(json!({ "index": index })))
        .await;
    picked.success
}

/// Ends the refuelling in the menu of GSX.
///
/// The original closes the menu of GSX, opens it again, chooses the service
/// of the refuelling and then chooses the option that ends it.
pub async fn complete_in_gsx(
    service: &GsxService,
    store: &FuelJobStore,
    job_id: &str,
) -> Result<(), String> {
    update_phase(store, "completing_gsx", "Completing GSX refueling");
    let closed = service.send_command("menu.close", None).await;
    if !closed.success {
        return Err("GSX did not close its current menu.".to_owned());
    }
    tokio::time::sleep(Duration::from_millis(700)).await;

    let opened = service.send_command("menu.open", None).await;
    if !opened.success {
        return Err("GSX did not open its services menu.".to_owned());
    }

    let Some(refueling_index) =
        wait_for_menu_entry(service, "refueling", Duration::from_secs(15)).await
    else {
        return Err("Could not find the GSX refueling menu item.".to_owned());
    };
    let picked = service
        .send_command("menu.pick", Some(json!({ "index": refueling_index })))
        .await;
    if !picked.success {
        return Err("GSX did not open the refueling service.".to_owned());
    }

    let complete_index =
        match wait_for_menu_entry(service, "complete now", Duration::from_secs(15)).await {
            Some(index) => Some(index),
            None => wait_for_menu_entry(service, "complete", Duration::from_secs(5)).await,
        };
    let Some(complete_index) = complete_index else {
        return Err("Could not find the GSX Complete Now option.".to_owned());
    };
    let complete = service
        .send_command("menu.pick", Some(json!({ "index": complete_index })))
        .await;
    if !complete.success {
        return Err(format!(
            "GSX did not acknowledge Complete Now: {}",
            complete.error
        ));
    }
    store.update(|job| {
        if job.job_id == job_id {
            job.complete_now_pressed = true;
        }
    });
    Ok(())
}

/// Stops the refuelling of GSX.
///
/// The original closes the menu of GSX, opens it again, chooses the service
/// that runs and then chooses the option that ends it.
pub async fn abort_refueling(service: &GsxService) -> Result<(), String> {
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

    let refueling_index = wait_for_menu_entry(service, "refueling", Duration::from_secs(12)).await;
    let Some(refueling_index) = refueling_index else {
        return Err("Could not find the active GSX refueling service in the menu.".to_owned());
    };
    let refueling_result = service
        .send_command("menu.pick", Some(json!({ "index": refueling_index })))
        .await;
    if !refueling_result.success {
        return Err(if refueling_result.error.trim().is_empty() {
            "GSX did not open the active refueling service.".to_owned()
        } else {
            refueling_result.error
        });
    }

    let abort_index = wait_for_menu_entry(service, "abort", Duration::from_secs(15)).await;
    let Some(abort_index) = abort_index else {
        return Err("GSX did not offer an Abort service option for refueling.".to_owned());
    };
    let abort_result = service
        .send_command("menu.pick", Some(json!({ "index": abort_index })))
        .await;
    if !abort_result.success {
        return Err(if abort_result.error.trim().is_empty() {
            "GSX did not accept the Abort service choice.".to_owned()
        } else {
            abort_result.error
        });
    }

    wait_for_abort_confirmation(service, Duration::from_secs(25)).await
}

/// Waits for an entry of the menu of GSX.
async fn wait_for_menu_entry(
    service: &GsxService,
    search_text: &str,
    timeout: Duration,
) -> Option<usize> {
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        let entries = menu_entries(&service.state());
        if let Some(index) = find_menu_entry_index(&entries, search_text) {
            return Some(index);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    None
}

/// Waits for GSX to confirm that the refuelling stopped.
///
/// The original accepts the confirmation when the service of GSX reports
/// that it ended or that it may run again for a second.
async fn wait_for_abort_confirmation(
    service: &GsxService,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut ready_since: Option<tokio::time::Instant> = None;
    while tokio::time::Instant::now() < deadline {
        if !service.is_connected() || !service.is_gsx_running() {
            return Err("GSX disconnected before confirming the abort.".to_owned());
        }
        let state_document = service.state();
        let refueling = refueling_service(&state_document);
        let state = refueling
            .as_ref()
            .and_then(|service| service.get("state"))
            .and_then(Value::as_str)
            .map(normalise_fuel_text)
            .unwrap_or_default();

        if state == "aborted" || state == "completed" {
            return Ok(());
        }

        let may_run_again = state == "available"
            && refueling
                .as_ref()
                .and_then(|service| service.get("canTrigger"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
        if may_run_again {
            let since = *ready_since.get_or_insert_with(tokio::time::Instant::now);
            if since.elapsed() >= Duration::from_secs(1) {
                return Ok(());
            }
        } else {
            ready_since = None;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Err("GSX accepted the abort choice but did not confirm that refueling stopped.".to_owned())
}

/// Ends the job of the refuelling.
fn complete_job(
    store: &FuelJobStore,
    health: &TimeoutHealth,
    job_id: &str,
    phase: &str,
    status_text: &str,
) {
    store.update(|job| {
        if job.job_id == job_id {
            job.active = false;
            job.phase = phase.to_owned();
            job.status_text = status_text.to_owned();
            job.error = String::new();
            job.menu_title = String::new();
            job.menu_entries = Vec::new();
        }
    });
    health.end();
}

/// Fails the job of the refuelling.
fn fail_job(store: &FuelJobStore, health: &TimeoutHealth, job_id: &str, error: &str) {
    store.update(|job| {
        if job.job_id == job_id {
            job.active = false;
            job.phase = "failed".to_owned();
            job.status_text = "GSX order failed".to_owned();
            job.error = error.to_owned();
        }
    });
    health.end();
}

#[cfg(test)]
mod tests {
    use super::visit_settings;
    use serde_json::json;

    #[test]
    fn reads_the_acceleration_of_the_settings_of_gsx() {
        let settings = json!([
            { "key": "refueling_time_acceleration", "value": 2.5 },
            { "key": "other", "value": 1 }
        ]);
        let mut acceleration = 1.0;
        visit_settings(&settings, &mut |key, value| {
            if key == "refueling_time_acceleration" {
                acceleration = value;
            }
        });
        assert_eq!(acceleration, 2.5);
    }

    #[test]
    fn keeps_the_default_acceleration_without_settings() {
        let settings = json!([{ "key": "other", "value": 1 }]);
        let mut acceleration = 1.0;
        visit_settings(&settings, &mut |key, value| {
            if key == "refueling_time_acceleration" {
                acceleration = value;
            }
        });
        assert_eq!(acceleration, 1.0);
    }
}
