//! The progress of the departure of GSX.
//!
//! The original connector watches the service of the departure of GSX and
//! the speed of the aircraft, so that the frontend of efbX knows whether the
//! aircraft waits for the pushback, whether it is pushed back and whether the
//! pushback has finished.
//!
//! The port keeps the same stages, the same evidence and the same rules.

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};

use super::protocol::find_service;

/// The time that the request of the departure stays alive.
///
/// The original keeps the stage of the request for fifteen seconds, because
/// the service of GSX needs a moment to answer.
const REQUEST_ACCEPTED_WINDOW: Duration = Duration::from_secs(15);

/// The stages of the departure.
pub mod stage {
    /// The connector does not know the stage of the departure.
    pub const UNKNOWN: &str = "UNKNOWN";
    /// The service of the departure of GSX does not run.
    pub const INACTIVE: &str = "INACTIVE";
    /// The original asked GSX to prepare the departure.
    pub const REQUESTED: &str = "REQUESTED";
    /// GSX prepares the departure.
    pub const PREPARING: &str = "PREPARING";
    /// GSX waits for the choice of the direction of the pushback.
    pub const READY_FOR_PUSH: &str = "READY_FOR_PUSH";
    /// GSX waits for the release of the parking brake.
    pub const AWAITING_BRAKE_RELEASE: &str = "AWAITING_BRAKE_RELEASE";
    /// GSX waits for the parking brake of the aircraft.
    pub const AWAITING_PARKING_BRAKE: &str = "AWAITING_PARKING_BRAKE";
    /// The aircraft is pushed back.
    pub const PUSHBACK_IN_PROGRESS: &str = "PUSHBACK_IN_PROGRESS";
    /// GSX waits for the confirmation of the start of the engines.
    pub const AWAITING_ENGINE_START_CONFIRMATION: &str = "AWAITING_ENGINE_START_CONFIRMATION";
    /// GSX finishes the pushback.
    pub const FINALISING_PUSHBACK: &str = "FINALISING_PUSHBACK";
    /// The departure has finished.
    pub const COMPLETED: &str = "COMPLETED";
}

/// The progress of the departure of GSX.
///
/// The original keeps this progress in static fields of the connector.
#[derive(Debug, Clone)]
pub struct DepartureProgress {
    /// The stage of the departure.
    stage: String,
    /// Whether the operator chose the direction of the pushback.
    direction_selected: bool,
    /// Whether the connector knows the direction of the pushback.
    direction_known: bool,
    /// Whether the aircraft moved.
    movement_seen: bool,
    /// Whether the connector saw the pushback.
    pushback_observed: bool,
    /// The moment of the last menu of the direction.
    last_menu_observation_utc: Option<String>,
    /// The moment of the last change of the stage.
    stage_changed_utc: Option<String>,
    /// The reason of the stage.
    evidence: String,
    /// The moment of the request of the departure.
    request_accepted: Option<Instant>,
    /// Whether a departure without GSX has finished.
    non_gsx_departure_completed: bool,
    /// The reason of the departure without GSX.
    non_gsx_departure_evidence: String,
}

impl Default for DepartureProgress {
    fn default() -> Self {
        Self {
            stage: stage::UNKNOWN.to_owned(),
            direction_selected: false,
            direction_known: false,
            movement_seen: false,
            pushback_observed: false,
            last_menu_observation_utc: None,
            stage_changed_utc: Some(now_utc()),
            evidence: "none".to_owned(),
            request_accepted: None,
            non_gsx_departure_completed: false,
            non_gsx_departure_evidence: "none".to_owned(),
        }
    }
}

impl DepartureProgress {
    /// Forgets the progress of the departure.
    ///
    /// The original resets the progress when the session with GSX begins
    /// again and when a new flight begins. It keeps the departure that did
    /// not use GSX when the caller asks for it.
    pub fn reset(&mut self, preserve_non_gsx_departure_completion: bool) {
        self.reset_locked(preserve_non_gsx_departure_completion);
    }

    /// Forgets the progress of the departure.
    ///
    /// The original keeps the departure that did not use GSX when the caller
    /// asks for it.
    fn reset_locked(&mut self, preserve_non_gsx_departure_completion: bool) {
        let keep = preserve_non_gsx_departure_completion && self.non_gsx_departure_completed;
        let evidence = self.non_gsx_departure_evidence.clone();
        self.stage = stage::UNKNOWN.to_owned();
        self.direction_selected = false;
        self.direction_known = false;
        self.movement_seen = false;
        self.pushback_observed = false;
        self.non_gsx_departure_completed = keep;
        self.non_gsx_departure_evidence = if keep { evidence } else { "none".to_owned() };
        self.last_menu_observation_utc = None;
        self.stage_changed_utc = Some(now_utc());
        self.request_accepted = None;
        self.evidence = "none".to_owned();
        if keep {
            self.set_stage(stage::COMPLETED, &self.non_gsx_departure_evidence.clone());
        }
    }

    /// Notes that the original asked GSX to prepare the departure.
    pub fn mark_requested(&mut self) {
        self.request_accepted = Some(Instant::now());
        self.set_stage(stage::REQUESTED, "efbx-departure-command-accepted");
        self.update(false, None, 0.0);
    }

    /// Notes that a departure without GSX has finished.
    pub fn mark_non_gsx_completed(&mut self, evidence: &str) {
        self.request_accepted = None;
        self.non_gsx_departure_completed = true;
        self.non_gsx_departure_evidence = evidence.to_owned();
        self.set_stage(stage::COMPLETED, evidence);
    }

    /// Notes that the operator chose the direction of the pushback.
    ///
    /// The original does not keep the direction itself, because the menu of
    /// GSX owns it.
    pub fn mark_direction_selected(
        &mut self,
        connected: bool,
        snapshot: Option<&Value>,
        ground_speed: f64,
    ) {
        self.update(connected, snapshot, ground_speed);
        if self.movement_seen
            || matches!(
                self.stage.as_str(),
                stage::PUSHBACK_IN_PROGRESS
                    | stage::AWAITING_ENGINE_START_CONFIRMATION
                    | stage::FINALISING_PUSHBACK
                    | stage::COMPLETED
            )
        {
            return;
        }
        self.direction_known = true;
        self.direction_selected = true;
        self.last_menu_observation_utc = Some(now_utc());
        self.set_stage(
            stage::AWAITING_BRAKE_RELEASE,
            "efbx-direction-pick-accepted",
        );
    }

    /// Notes the stage of the departure.
    fn set_stage(&mut self, stage: &str, evidence: &str) {
        if self.stage != stage {
            self.stage = stage.to_owned();
            self.stage_changed_utc = Some(now_utc());
        }
        self.evidence = evidence.to_owned();
    }

    /// Reads the state of the service of the departure of GSX.
    fn service_state(snapshot: Option<&Value>) -> (String, Option<i64>, String) {
        let service = find_service(snapshot, "Departure");
        let state = service
            .as_ref()
            .and_then(|service| service.get("state"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let raw = service
            .as_ref()
            .and_then(|service| service.get("stateRaw"))
            .and_then(Value::as_i64);
        let phase = service
            .as_ref()
            .and_then(|service| service.get("detail"))
            .and_then(|detail| detail.get("phase"))
            .and_then(Value::as_str)
            .or_else(|| {
                service
                    .as_ref()
                    .and_then(|service| service.get("statusText"))
                    .and_then(Value::as_str)
            })
            .unwrap_or_default()
            .trim()
            .to_owned();
        (state, raw, phase)
    }

    /// Reads the progress of the departure from the state of GSX.
    ///
    /// This is the port of `UpdateGsxDepartureProgressLocked` of the
    /// original.
    pub fn update(&mut self, connected: bool, snapshot: Option<&Value>, ground_speed: f64) {
        if self.non_gsx_departure_completed {
            let evidence = self.non_gsx_departure_evidence.clone();
            self.set_stage(stage::COMPLETED, &evidence);
            return;
        }
        let Some(snapshot) = snapshot else {
            return;
        };
        if !connected {
            return;
        }

        let (service_state, service_raw, gsx_phase) = Self::service_state(Some(snapshot));
        let performing = service_state.eq_ignore_ascii_case("performing") || service_raw == Some(5);
        let preparing = performing
            || service_state.eq_ignore_ascii_case("requested")
            || service_state.eq_ignore_ascii_case("allocated")
            || service_raw == Some(4);
        let finished = service_state.eq_ignore_ascii_case("completed")
            || service_state.eq_ignore_ascii_case("performed");
        let available = service_state.eq_ignore_ascii_case("available") || service_raw == Some(1);

        if finished || (available && (self.pushback_observed || self.stage == stage::COMPLETED)) {
            self.set_stage(stage::COMPLETED, "gsx-departure-service-finished");
            return;
        }

        if !preparing {
            let request_alive = self.stage == stage::REQUESTED
                && self
                    .request_accepted
                    .is_some_and(|accepted| accepted.elapsed() < REQUEST_ACCEPTED_WINDOW);
            if !request_alive && self.stage != stage::INACTIVE {
                self.reset_locked(false);
                self.set_stage(stage::INACTIVE, "gsx-departure-service");
            }
            return;
        }

        if self.stage == stage::INACTIVE || self.stage == stage::COMPLETED {
            self.reset_locked(false);
        }
        self.request_accepted = None;

        if !performing {
            self.set_stage(stage::PREPARING, "gsx-departure-requested");
        } else if ground_speed.is_finite() && ground_speed.abs() >= 2.0 {
            self.pushback_observed = true;
            self.movement_seen = true;
            self.direction_known = true;
            self.direction_selected = true;
            self.set_stage(stage::PUSHBACK_IN_PROGRESS, "aircraft-movement-detected");
        } else if !self.movement_seen && is_release_parking_brakes_white_message(snapshot) {
            self.direction_known = true;
            self.direction_selected = true;
            self.set_stage(
                stage::AWAITING_BRAKE_RELEASE,
                "gsx-white-release-parking-brakes-message",
            );
        } else if contains_any(
            &gsx_phase,
            &[
                "detaching towbar",
                "unlocking nose gear",
                "removing bypass pin",
                "walking to salute",
            ],
        ) {
            self.pushback_observed = true;
            self.movement_seen = true;
            self.direction_known = true;
            self.direction_selected = true;
            self.set_stage(
                stage::FINALISING_PUSHBACK,
                "gsx-post-engine-start-confirmation",
            );
        } else if contains_any(
            &gsx_phase,
            &[
                "waiting for engine-start confirmation",
                "waiting for good engine",
            ],
        ) {
            self.pushback_observed = true;
            self.movement_seen = true;
            self.direction_known = true;
            self.direction_selected = true;
            self.set_stage(
                stage::AWAITING_ENGINE_START_CONFIRMATION,
                "gsx-engine-start-confirmation",
            );
        } else if contains_any(
            &gsx_phase,
            &[
                "waiting for you to set parking brakes",
                "waiting for parking brake",
            ],
        ) {
            self.pushback_observed = true;
            self.movement_seen = true;
            self.direction_known = true;
            self.direction_selected = true;
            self.set_stage(
                stage::AWAITING_PARKING_BRAKE,
                "gsx-waiting-for-parking-brake",
            );
        } else if gsx_phase.eq_ignore_ascii_case("pushing back") {
            self.pushback_observed = true;
            self.movement_seen = true;
            self.direction_known = true;
            self.direction_selected = true;
            self.set_stage(stage::PUSHBACK_IN_PROGRESS, "gsx-pushing-back");
        } else if contains_any(
            &gsx_phase,
            &[
                "waiting for you to release parking brakes",
                "waiting for parking brake release",
                "waiting for you to release parking brake",
            ],
        ) {
            self.direction_known = true;
            self.direction_selected = true;
            self.set_stage(stage::AWAITING_BRAKE_RELEASE, "gsx-awaiting-brake-release");
        } else if !self.direction_selected {
            let menu_shown = snapshot
                .get("menuShown")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let title = snapshot
                .get("menu")
                .and_then(|menu| menu.get("title"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let entries = snapshot
                .get("menu")
                .and_then(|menu| menu.get("entries"))
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let direction_picker_shown =
                menu_shown && title.eq_ignore_ascii_case("Select pushback direction");
            let direction_requested_by_interrupt_menu = menu_shown
                && title.eq_ignore_ascii_case("Interrupt pushback?")
                && entries.iter().any(|entry| {
                    entry
                        .trim()
                        .eq_ignore_ascii_case("Select pushback direction")
                });
            if direction_picker_shown || direction_requested_by_interrupt_menu {
                self.direction_known = true;
                self.direction_selected = false;
                self.last_menu_observation_utc = Some(now_utc());
                self.set_stage(stage::READY_FOR_PUSH, "gsx-direction-picker");
            } else if self.stage != stage::READY_FOR_PUSH {
                self.set_stage(stage::PREPARING, "gsx-departure-performing-unconfirmed");
            }
        }
    }

    /// The answer of the progress of the departure.
    ///
    /// The original names the fields of the answer after the fields of its
    /// structure.
    pub fn payload(
        &self,
        connected: bool,
        snapshot: Option<&Value>,
        parking_brake_set: bool,
        ground_speed: f64,
    ) -> Value {
        let state = if connected && snapshot.is_some() {
            self.stage.as_str()
        } else {
            stage::UNKNOWN
        };
        let direction_selected = if self.direction_known {
            Value::Bool(self.direction_selected)
        } else {
            Value::Null
        };
        let ground_speed_kt = if ground_speed.is_finite() {
            Value::from(crate::sim_state::round_to_even(ground_speed, 2))
        } else {
            Value::Null
        };
        let (_, _, gsx_phase) = Self::service_state(snapshot);
        let confirmed = matches!(
            self.stage.as_str(),
            stage::AWAITING_BRAKE_RELEASE
                | stage::AWAITING_PARKING_BRAKE
                | stage::READY_FOR_PUSH
                | stage::PUSHBACK_IN_PROGRESS
                | stage::AWAITING_ENGINE_START_CONFIRMATION
                | stage::FINALISING_PUSHBACK
                | stage::COMPLETED
        );

        json!({
            "state": state,
            "directionSelected": direction_selected,
            "selectedDirection": Value::Null,
            "parkingBrakeSet": parking_brake_set,
            "groundSpeedKt": ground_speed_kt,
            "movementDetected": self.movement_seen,
            "gsxPhase": gsx_phase,
            "confirmed": confirmed,
            "evidence": self.evidence.clone(),
            "lastMenuObservationUtc": self.last_menu_observation_utc.clone(),
            "stateChangedUtc": self.stage_changed_utc.clone(),
        })
    }
}

/// The progress of the departure, shared between the tasks.
///
/// The original keeps this progress in static fields, so the port shares it
/// between the tasks of the connector.
#[derive(Clone, Default)]
pub struct DepartureStore {
    inner: std::sync::Arc<Mutex<DepartureProgress>>,
}

impl DepartureStore {
    /// Builds an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the progress of the departure from the state of GSX.
    pub fn update(&self, connected: bool, snapshot: Option<&Value>, ground_speed: f64) {
        if let Ok(mut progress) = self.inner.lock() {
            progress.update(connected, snapshot, ground_speed);
        }
    }

    /// Notes that the original asked GSX to prepare the departure.
    pub fn mark_requested(&self) {
        if let Ok(mut progress) = self.inner.lock() {
            progress.mark_requested();
        }
    }

    /// Notes that a departure without GSX has finished.
    pub fn mark_non_gsx_completed(&self, evidence: &str) {
        if let Ok(mut progress) = self.inner.lock() {
            progress.mark_non_gsx_completed(evidence);
        }
    }

    /// Notes that the operator chose the direction of the pushback.
    pub fn mark_direction_selected(
        &self,
        connected: bool,
        snapshot: Option<&Value>,
        ground_speed: f64,
    ) {
        if let Ok(mut progress) = self.inner.lock() {
            progress.mark_direction_selected(connected, snapshot, ground_speed);
        }
    }

    /// Forgets the progress of the departure.
    ///
    /// The original keeps the departure that did not use GSX when the caller
    /// asks for it.
    pub fn reset(&self, preserve_non_gsx_departure_completion: bool) {
        if let Ok(mut progress) = self.inner.lock() {
            progress.reset(preserve_non_gsx_departure_completion);
        }
    }

    /// The answer of the progress of the departure.
    pub fn payload(
        &self,
        connected: bool,
        snapshot: Option<&Value>,
        parking_brake_set: bool,
        ground_speed: f64,
    ) -> Value {
        self.inner
            .lock()
            .map(|progress| progress.payload(connected, snapshot, parking_brake_set, ground_speed))
            .unwrap_or_else(|_| Value::Null)
    }
}

/// Whether the text names one of the phrases.
///
/// The original compares the text of the phase of GSX with the phrases of the
/// departure, without regard to the case.
fn contains_any(text: &str, phrases: &[&str]) -> bool {
    let text = text.to_ascii_lowercase();
    phrases
        .iter()
        .any(|phrase| text.contains(&phrase.to_ascii_lowercase()))
}

/// Whether GSX asks the operator to release the parking brake.
///
/// The original reads the message of GSX and accepts it only when the text is
/// white, because GSX writes the message of the brake in another colour when
/// the aircraft may not move.
fn is_release_parking_brakes_white_message(snapshot: &Value) -> bool {
    let Some(message) = snapshot
        .get("message")
        .or_else(|| snapshot.get("Message"))
        .filter(|message| message.is_object())
    else {
        return false;
    };
    let visible = message
        .get("visible")
        .or_else(|| message.get("Visible"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !visible {
        return false;
    }
    let text = message
        .get("text")
        .or_else(|| message.get("Text"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let colour = message
        .get("color")
        .or_else(|| message.get("colour"))
        .or_else(|| message.get("Color"))
        .or_else(|| message.get("Colour"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    text.to_ascii_lowercase().contains("release parking brakes")
        && colour.eq_ignore_ascii_case("WHITE")
}

/// The current time in the round-trip format of the original.
fn now_utc() -> String {
    crate::utc::format_utc(Some(SystemTime::now())).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{stage, DepartureProgress};
    use serde_json::json;

    #[test]
    fn does_not_know_the_departure_without_a_session() {
        let progress = DepartureProgress::default();
        let answer = progress.payload(false, None, false, 0.0);
        assert_eq!(answer["state"], json!(stage::UNKNOWN));
        assert_eq!(answer["directionSelected"], json!(null));
        assert_eq!(answer["confirmed"], json!(false));
    }

    #[test]
    fn waits_for_the_direction_of_the_pushback() {
        let mut progress = DepartureProgress::default();
        let snapshot = json!({
            "menuShown": true,
            "menu": { "title": "Select pushback direction", "entries": [ "Pushback left" ] },
            "services": [
                { "id": "Departure", "state": "performing", "stateRaw": 5, "detail": { "phase": "" } }
            ]
        });
        progress.update(true, Some(&snapshot), 0.0);
        assert_eq!(progress.stage, stage::READY_FOR_PUSH);
        assert!(!progress.direction_selected);
        assert!(progress.direction_known);
    }

    #[test]
    fn sees_the_pushback_of_the_aircraft() {
        let mut progress = DepartureProgress::default();
        let snapshot = json!({
            "services": [
                { "id": "Departure", "state": "performing", "stateRaw": 5, "detail": { "phase": "Pushing back" } }
            ]
        });
        progress.update(true, Some(&snapshot), 0.0);
        assert_eq!(progress.stage, stage::PUSHBACK_IN_PROGRESS);
        assert!(progress.movement_seen);
        assert!(progress.direction_selected);
    }

    #[test]
    fn finishes_the_departure_with_the_service_of_gsx() {
        let mut progress = DepartureProgress::default();
        let snapshot = json!({
            "services": [
                { "id": "Departure", "state": "completed", "detail": { "phase": "Completed" } }
            ]
        });
        progress.update(true, Some(&snapshot), 0.0);
        assert_eq!(progress.stage, stage::COMPLETED);
        assert_eq!(progress.evidence, json!("gsx-departure-service-finished"));
    }

    #[test]
    fn keeps_the_departure_without_gsx() {
        let mut progress = DepartureProgress::default();
        progress.mark_non_gsx_completed("efbx-self-manoeuvring-stand-confirmed");
        let snapshot = json!({
            "services": [
                { "id": "Departure", "state": "available", "stateRaw": 1 }
            ]
        });
        progress.update(true, Some(&snapshot), 0.0);
        assert_eq!(progress.stage, stage::COMPLETED);
        assert_eq!(
            progress.evidence,
            json!("efbx-self-manoeuvring-stand-confirmed")
        );
    }
}
