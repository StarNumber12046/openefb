//! The health of the operation of GSX when it stalls.
//!
//! The original connector watches the operation of GSX and reports how long
//! it did not change. The frontend offers the operator to wait longer or to
//! restart Couatl.

use std::path::Path;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

/// The time that the operator may wait for GSX by default.
const DEFAULT_TIMEOUT_SECONDS: i64 = 200;

/// The smallest time that the operator may wait for GSX.
const MINIMUM_TIMEOUT_SECONDS: i64 = 30;

/// The largest time that the operator may wait for GSX.
const MAXIMUM_TIMEOUT_SECONDS: i64 = 900;

/// The state of the watch of the operation of GSX.
#[derive(Debug, Clone, Default)]
struct HealthState {
    /// Whether the watch runs.
    active: bool,
    /// The job that the watch follows.
    job_id: String,
    /// The time of the start of the watch.
    started_utc: Option<String>,
    /// The time of the last change of the operation.
    last_change_utc: Option<String>,
    /// The reason of the last change.
    last_change_reason: String,
    /// The detail of the last change.
    last_change_detail: String,
    /// The number of the changes.
    revision: u64,
    /// Whether the operator has to choose.
    waiting_for_user_choice: bool,
    /// Whether the connector wrote the stall in its log.
    stall_logged: bool,
}

/// The watch of the operation of GSX.
///
/// The original keeps the watch in a static field and guards it with a lock.
#[derive(Clone, Default)]
pub struct TimeoutHealth {
    inner: Arc<Inner>,
}

/// The state that the watch shares between its tasks.
#[derive(Default)]
struct Inner {
    /// The state of the watch.
    state: RwLock<HealthState>,
    /// The time that the preference of the operator was read.
    preference_read: RwLock<Option<SystemTime>>,
    /// The time that the operator may wait for GSX.
    preference: RwLock<Option<i64>>,
}

impl TimeoutHealth {
    /// Builds a watch without a running operation.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts the watch of a job.
    pub fn begin(&self, job_id: &str, reason: &str, detail: &str) {
        if let Ok(mut state) = self.inner.state.write() {
            let now = now_utc();
            state.active = true;
            state.job_id = job_id.to_owned();
            state.started_utc = Some(now.clone());
            state.last_change_utc = Some(now);
            state.last_change_reason = reason.to_owned();
            state.last_change_detail = detail.to_owned();
            state.revision += 1;
            state.waiting_for_user_choice = false;
            state.stall_logged = false;
        }
    }

    /// Notes that the operation changed.
    pub fn progress(&self, reason: &str, detail: &str) {
        if let Ok(mut state) = self.inner.state.write() {
            if !state.active {
                return;
            }
            state.last_change_utc = Some(now_utc());
            state.last_change_reason = reason.to_owned();
            state.last_change_detail = detail.to_owned();
            state.revision += 1;
            state.waiting_for_user_choice = false;
            state.stall_logged = false;
        }
    }

    /// Stops the watch.
    pub fn end(&self) {
        if let Ok(mut state) = self.inner.state.write() {
            state.active = false;
            state.waiting_for_user_choice = false;
        }
    }

    /// The time that the operator may wait for GSX.
    ///
    /// The original reads the preference of the operator from the settings
    /// of the account and keeps it for one second.
    pub fn timeout_seconds(&self, settings_path: Option<&Path>) -> i64 {
        let now = SystemTime::now();
        if let Ok(read) = self.inner.preference_read.read() {
            if let Some(read) = *read {
                if now.duration_since(read).unwrap_or_default() < Duration::from_secs(1) {
                    return self
                        .inner
                        .preference
                        .read()
                        .ok()
                        .and_then(|value| *value)
                        .unwrap_or(DEFAULT_TIMEOUT_SECONDS);
                }
            }
        }

        let mut seconds = DEFAULT_TIMEOUT_SECONDS;
        if let Some(path) = settings_path {
            if let Ok(document) = crate::settings_file::SettingsFile::read(path) {
                let user_id = document
                    .get("root")
                    .and_then(|root| root.get("loggedInUserID"))
                    .map(|value| value.to_string())
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                if !user_id.is_empty() {
                    if let Some(configured) = document
                        .get(&user_id)
                        .and_then(|account| account.get("index"))
                        .and_then(|index| index.get("gsxStallTimeoutSeconds"))
                        .and_then(|value| value.as_i64())
                    {
                        seconds =
                            configured.clamp(MINIMUM_TIMEOUT_SECONDS, MAXIMUM_TIMEOUT_SECONDS);
                    }
                }
            }
        }

        if let Ok(mut read) = self.inner.preference_read.write() {
            *read = Some(now);
        }
        if let Ok(mut preference) = self.inner.preference.write() {
            *preference = Some(seconds);
        }
        seconds
    }

    /// The answer of the route of the health.
    ///
    /// The original names the fields of the answer after the fields of its
    /// structure.
    pub fn payload(&self, settings_path: Option<&Path>, complete_now_available: bool) -> Value {
        let timeout_seconds = self.timeout_seconds(settings_path);
        let Ok(state) = self.inner.state.read() else {
            return json!({ "success": true, "active": false });
        };
        let elapsed = match (&state.active, state.last_change_utc.as_ref()) {
            (true, Some(_)) => state
                .last_change_utc
                .as_ref()
                .and_then(|stamp| parse_utc(stamp))
                .map(|stamp| now_seconds().saturating_sub(stamp))
                .unwrap_or(0)
                .max(0),
            _ => 0,
        };
        let stalled = state.active && elapsed >= timeout_seconds;
        let remaining = if stalled {
            0
        } else {
            (timeout_seconds - elapsed).max(0)
        };
        let justification = if state.last_change_detail.trim().is_empty() {
            state.last_change_reason.clone()
        } else {
            format!("{}: {}", state.last_change_reason, state.last_change_detail)
        };
        json!({
            "success": true,
            "active": state.active,
            "jobId": state.job_id,
            "stalled": stalled,
            "timeoutSeconds": timeout_seconds,
            "secondsSinceLastChange": (elapsed as f64 * 10.0).round() / 10.0,
            "remainingSeconds": remaining,
            "startedUtc": state.started_utc.clone().unwrap_or_default(),
            "lastChangeUtc": state.last_change_utc.clone().unwrap_or_default(),
            "lastChangeReason": state.last_change_reason,
            "lastChangeDetail": state.last_change_detail,
            "lastChangeJustification": justification,
            "revision": state.revision,
            "waitingForUserChoice": state.waiting_for_user_choice,
            "completeNowAvailable": complete_now_available,
            "completeNowFailureReason": "",
            "completeNowFailureTechnicalDetail": "",
            "recommendedAction": if complete_now_available { "complete_now_or_restart_couatl" } else { "restart_couatl" },
            "observedAtUtc": now_utc(),
        })
    }

    /// Lets the operator wait longer.
    ///
    /// The original refuses the request when the watch does not run or when
    /// it follows another job.
    pub fn keep_waiting(&self, requested_job_id: &str) -> bool {
        let Ok(mut state) = self.inner.state.write() else {
            return false;
        };
        if !state.active {
            return false;
        }
        if !requested_job_id.trim().is_empty() && requested_job_id != state.job_id {
            return false;
        }
        state.last_change_utc = Some(now_utc());
        state.last_change_reason = "User chose Keep Waiting".to_owned();
        state.last_change_detail =
            "The three-minute GSX stall timer was restarted by the user.".to_owned();
        state.waiting_for_user_choice = false;
        state.stall_logged = false;
        state.revision += 1;
        true
    }
}

/// The current time in the round-trip format of the original.
fn now_utc() -> String {
    crate::utc::format_utc(Some(SystemTime::now())).unwrap_or_default()
}

/// The current time in seconds since the Unix epoch.
fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default()
}

/// Reads the seconds of a time in the round-trip format of the original.
fn parse_utc(stamp: &str) -> Option<i64> {
    let (date, time) = stamp.split_once('T')?;
    let mut date_parts = date.split('-');
    let year = date_parts.next()?.parse::<i64>().ok()?;
    let month = date_parts.next()?.parse::<i64>().ok()?;
    let day = date_parts.next()?.parse::<i64>().ok()?;
    let time = time.trim_end_matches('Z');
    let time = time.split('.').next()?;
    let mut time_parts = time.split(':');
    let hour = time_parts.next()?.parse::<i64>().ok()?;
    let minute = time_parts.next()?.parse::<i64>().ok()?;
    let second = time_parts.next()?.parse::<i64>().ok()?;
    let days = crate::utc::days_from_civil(year, month as u32, day as u32);
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::TimeoutHealth;

    #[test]
    fn answers_that_no_operation_runs() {
        let health = TimeoutHealth::new();
        let payload = health.payload(None, true);
        assert_eq!(payload["success"], serde_json::json!(true));
        assert_eq!(payload["active"], serde_json::json!(false));
        assert_eq!(payload["timeoutSeconds"], serde_json::json!(200));
        assert_eq!(payload["stalled"], serde_json::json!(false));
    }

    #[test]
    fn refuses_to_wait_when_no_operation_runs() {
        let health = TimeoutHealth::new();
        assert!(!health.keep_waiting(""));
    }

    #[test]
    fn lets_the_operator_wait_longer() {
        let health = TimeoutHealth::new();
        health.begin("job-1", "The operation of GSX did not change.", "");
        assert!(health.keep_waiting("job-1"));
        assert!(!health.keep_waiting("job-2"));
        let payload = health.payload(None, true);
        assert_eq!(
            payload["lastChangeReason"],
            serde_json::json!("User chose Keep Waiting")
        );
        assert_eq!(payload["revision"], serde_json::json!(2));
    }
}
