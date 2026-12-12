//! The connection and the recovery lifecycle of the original connector.
//!
//! The original connector keeps a fair amount of state in static fields:
//! the session number, the poll counter, the heartbeat of the last aircraft
//! callback, the recovery bookkeeping and the reconnect cooldown. All of it
//! is pure bookkeeping, so it is ported here as a plain state machine that
//! can be tested without a running simulator.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, SystemTime};

/// The interval that the connector waits when the simulator is not running.
pub const NO_SIMULATOR_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// The delay of the first failed connection attempt.
pub const INITIAL_RETRY_DELAY: Duration = Duration::from_secs(5);

/// The longest delay between two failed connection attempts.
pub const MAXIMUM_RETRY_DELAY: Duration = Duration::from_secs(30);

/// The age of the last aircraft callback after which the session is stale.
pub const STALE_RECONNECT_SECONDS: u64 = 10;

/// The shortest time between two recovery attempts.
pub const RECONNECT_COOLDOWN_SECONDS: u64 = 30;

/// The interval of the connection loop while a session is established.
pub const CONNECTED_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// The reason of a recovery request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryReason {
    /// The telemetry of the aircraft stopped.
    StaleAircraftTelemetry,
    /// A user asked for a reconnect.
    ManualRequest,
    /// The transport of an operation failed.
    OperationTransportFailure,
}

impl RecoveryReason {
    /// The text of the reason, as the original writes it into its log.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StaleAircraftTelemetry => "stale_aircraft_telemetry",
            Self::ManualRequest => "manual_request",
            Self::OperationTransportFailure => "operation_transport_failure",
        }
    }
}

impl std::fmt::Display for RecoveryReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The state of a pending recovery.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RecoveryStatus {
    /// Whether a recovery is waiting for a new aircraft callback.
    pub pending: bool,
    /// The reason of the first signal of the pending recovery.
    pub reason: String,
    /// The session that was lost.
    pub from_session: u64,
    /// The moment of the request.
    pub requested_at: Option<SystemTime>,
}

/// The health of the SimConnect session.
///
/// The fields mirror the anonymous object that the original connector
/// returns from `GetSimConnectHealthSnapshot()`.
#[derive(Debug, Clone)]
pub struct HealthSnapshot {
    /// The number of the current session.
    pub session: u64,
    /// Whether the native session is established.
    pub connected: bool,
    /// Whether the connector considers the simulator running.
    pub running: bool,
    /// Whether the published telemetry has a fresh sample.
    pub location_connected: bool,
    /// Whether a simulator process is running.
    pub simulator_process_running: bool,
    /// The title of the loaded aircraft.
    pub aircraft_title: String,
    /// The moment of the last aircraft callback.
    pub last_aircraft_callback_at: Option<SystemTime>,
    /// The age of the last aircraft callback in seconds.
    pub aircraft_callback_age_seconds: Option<f64>,
    /// The moment of the last published telemetry.
    pub last_location_update_at: Option<SystemTime>,
    /// The number of the polls.
    pub poll_count: u64,
    /// The moment of the last poll.
    pub last_poll_start_at: Option<SystemTime>,
    /// The age of the last poll in seconds.
    pub poll_age_seconds: Option<f64>,
    /// The moment of the last recovery attempt.
    pub last_recovery_attempt_at: Option<SystemTime>,
    /// How often a recovery was requested.
    pub recovery_requested_count: u64,
    /// How often a recovery succeeded.
    pub recovery_succeeded_count: u64,
    /// How often a connection attempt during a recovery failed.
    pub recovery_failed_connection_attempts: u64,
    /// The state of the pending recovery.
    pub recovery: RecoveryStatus,
}

impl Default for HealthSnapshot {
    fn default() -> Self {
        Self {
            session: 0,
            connected: false,
            running: false,
            location_connected: false,
            simulator_process_running: false,
            // The original initialises the title of the location with the
            // text `None`.
            aircraft_title: "None".to_owned(),
            last_aircraft_callback_at: None,
            aircraft_callback_age_seconds: None,
            last_location_update_at: None,
            poll_count: 0,
            last_poll_start_at: None,
            poll_age_seconds: None,
            last_recovery_attempt_at: None,
            recovery_requested_count: 0,
            recovery_succeeded_count: 0,
            recovery_failed_connection_attempts: 0,
            recovery: RecoveryStatus::default(),
        }
    }
}

/// The result of a manual reconnect request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManualReconnect {
    /// The reconnect was queued.
    Queued,
    /// No simulator process is running.
    SimulatorProcessNotRunning,
    /// The lifecycle is busy with another operation.
    LifecycleLockBusy,
    /// There is no native session.
    NoNativeSession,
}

impl ManualReconnect {
    /// The text of the result, as the original returns it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "reconnect_queued",
            Self::SimulatorProcessNotRunning => "simulator_process_not_running",
            Self::LifecycleLockBusy => "lifecycle_lock_busy",
            Self::NoNativeSession => "no_native_session",
        }
    }
}

impl std::fmt::Display for ManualReconnect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The connection lifecycle of the SimConnect adapter.
///
/// The state machine owns the session number, the poll counter, the
/// heartbeat and the recovery bookkeeping of the original connector.
#[derive(Debug)]
pub struct Lifecycle {
    session_number: AtomicU64,
    poll_number: AtomicU64,
    transport_failures: AtomicU64,
    last_aircraft_callback_ticks: AtomicU64,
    last_poll_start_ticks: AtomicU64,
    last_recovery_attempt_ticks: AtomicU64,
    stale_episode_session: AtomicI64,
    recovery_requested_count: AtomicU64,
    recovery_succeeded_count: AtomicU64,
    recovery_failed_connect_count: AtomicU64,
    connected: AtomicBool,
    running: AtomicBool,
    location_connected: AtomicBool,
    operation_ready_session: AtomicU64,
    has_native_session: AtomicBool,
    recovery: Mutex<RecoveryStatus>,
    last_location_update: RwLock<Option<SystemTime>>,
    aircraft_title: RwLock<String>,
    lifecycle_busy: Mutex<()>,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self::new()
    }
}

impl Lifecycle {
    /// Builds a lifecycle in the state of a fresh process.
    pub fn new() -> Self {
        Self {
            session_number: AtomicU64::new(0),
            poll_number: AtomicU64::new(0),
            transport_failures: AtomicU64::new(0),
            last_aircraft_callback_ticks: AtomicU64::new(0),
            last_poll_start_ticks: AtomicU64::new(0),
            last_recovery_attempt_ticks: AtomicU64::new(0),
            stale_episode_session: AtomicI64::new(0),
            recovery_requested_count: AtomicU64::new(0),
            recovery_succeeded_count: AtomicU64::new(0),
            recovery_failed_connect_count: AtomicU64::new(0),
            connected: AtomicBool::new(false),
            running: AtomicBool::new(false),
            location_connected: AtomicBool::new(false),
            operation_ready_session: AtomicU64::new(0),
            has_native_session: AtomicBool::new(false),
            recovery: Mutex::new(RecoveryStatus::default()),
            last_location_update: RwLock::new(None),
            aircraft_title: RwLock::new("None".to_owned()),
            lifecycle_busy: Mutex::new(()),
        }
    }

    /// The number of the current session.
    pub fn session_number(&self) -> u64 {
        self.session_number.load(Ordering::Acquire)
    }

    /// The number of the polls.
    pub fn poll_number(&self) -> u64 {
        self.poll_number.load(Ordering::Acquire)
    }

    /// How often the transport failed.
    pub fn transport_failures(&self) -> u64 {
        self.transport_failures.load(Ordering::Acquire)
    }

    /// Whether the native session is established.
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    /// Whether the connector considers the simulator running.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Whether the published telemetry has a fresh sample.
    pub fn is_location_connected(&self) -> bool {
        self.location_connected.load(Ordering::Acquire)
    }

    /// The session that is allowed to run an operation.
    ///
    /// The original keeps the reference of the session that delivered the
    /// aircraft telemetry. Only that session may set fuel or open a door.
    pub fn operation_ready_session(&self) -> Option<u64> {
        match self.operation_ready_session.load(Ordering::Acquire) {
            0 => None,
            session => Some(session),
        }
    }

    /// The title of the loaded aircraft.
    pub fn aircraft_title(&self) -> String {
        self.aircraft_title
            .read()
            .map(|title| title.clone())
            .unwrap_or_else(|_| "None".to_owned())
    }

    /// The state of the pending recovery.
    pub fn recovery_status(&self) -> RecoveryStatus {
        self.recovery
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default()
    }

    /// The delay before the next connection attempt.
    ///
    /// The original backs off exponentially from five to thirty seconds.
    pub fn retry_delay(consecutive_failures: u32) -> Duration {
        let exponent = consecutive_failures.saturating_sub(1).min(3);
        let seconds = INITIAL_RETRY_DELAY.as_secs_f64() * 2f64.powi(exponent as i32);
        let capped = seconds.min(MAXIMUM_RETRY_DELAY.as_secs_f64());
        Duration::from_secs_f64(capped)
    }

    /// Records a successful connection and opens a new session.
    ///
    /// The original disposes the previous session, creates a new one and
    /// increments the session number.
    pub fn on_connected(&self) -> u64 {
        self.has_native_session.store(true, Ordering::Release);
        self.connected.store(true, Ordering::Release);
        self.running.store(true, Ordering::Release);
        self.last_aircraft_callback_ticks
            .store(0, Ordering::Release);
        self.session_number.fetch_add(1, Ordering::Release) + 1
    }

    /// Records a failed connection attempt.
    pub fn on_connect_failed(&self) {
        self.connected.store(false, Ordering::Release);
        self.report_recovery_progress(true);
    }

    /// Records a closed session.
    ///
    /// The original clears the operation ready session, the connected flags
    /// and the aircraft identity.
    pub fn on_disconnected(&self) {
        self.operation_ready_session.store(0, Ordering::Release);
        self.location_connected.store(false, Ordering::Release);
        self.connected.store(false, Ordering::Release);
        self.running.store(false, Ordering::Release);
        self.has_native_session.store(false, Ordering::Release);
        self.last_aircraft_callback_ticks
            .store(0, Ordering::Release);
        if let Ok(mut title) = self.aircraft_title.write() {
            *title = "None".to_owned();
        }
        if let Ok(mut update) = self.last_location_update.write() {
            *update = None;
        }
    }

    /// Starts a poll and returns its number.
    pub fn begin_poll(&self) -> u64 {
        self.begin_poll_at(SystemTime::now())
    }

    /// Starts a poll at the given moment and returns its number.
    pub fn begin_poll_at(&self, now: SystemTime) -> u64 {
        self.last_poll_start_ticks
            .store(ticks_of(now), Ordering::Release);
        self.poll_number.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// Records a transport failure of a poll.
    pub fn record_transport_failure(&self) {
        self.transport_failures.fetch_add(1, Ordering::AcqRel);
    }

    /// Records an aircraft callback.
    ///
    /// The first callback of a session publishes the operation ready session
    /// and reports a successful recovery when a recovery was pending.
    pub fn on_aircraft_callback(&self, session: u64, title: &str, now: SystemTime) {
        if session != self.session_number() {
            return;
        }

        let first = self
            .last_aircraft_callback_ticks
            .swap(ticks_of(now), Ordering::AcqRel)
            == 0;
        self.operation_ready_session
            .store(session, Ordering::Release);
        self.location_connected.store(true, Ordering::Release);
        if let Ok(mut stored) = self.aircraft_title.write() {
            *stored = title.to_owned();
        }
        if let Ok(mut update) = self.last_location_update.write() {
            *update = Some(now);
        }
        if first {
            self.report_recovery_success(session);
        }
    }

    /// The age of the last aircraft callback in seconds.
    ///
    /// The original returns `-1.0` when no callback was received yet.
    pub fn aircraft_callback_age_seconds(&self, now: SystemTime) -> Option<f64> {
        let ticks = self.last_aircraft_callback_ticks.load(Ordering::Acquire);
        if ticks == 0 {
            return None;
        }
        Some(seconds_between(ticks_of(now), ticks))
    }

    /// The age of the last poll in seconds.
    ///
    /// The original returns `-1.0` when no poll was started yet.
    pub fn poll_age_seconds(&self, now: SystemTime) -> Option<f64> {
        let ticks = self.last_poll_start_ticks.load(Ordering::Acquire);
        if ticks == 0 {
            return None;
        }
        Some(seconds_between(ticks_of(now), ticks))
    }

    /// Requests a reconnect of the current session.
    ///
    /// The original only acts when the failed session is the current one.
    /// The first reason of a pending recovery is kept.
    pub fn request_reconnect(&self, failed_session: u64, reason: RecoveryReason) {
        if failed_session != self.session_number() {
            return;
        }

        self.record_recovery_request(reason);
        self.operation_ready_session.store(0, Ordering::Release);
        self.location_connected.store(false, Ordering::Release);
        self.running.store(false, Ordering::Release);
        self.connected.store(false, Ordering::Release);
    }

    /// Requests a manual reconnect.
    ///
    /// The original refuses the request when the simulator is not running,
    /// when the lifecycle lock is busy or when there is no native session.
    pub fn request_manual_reconnect(
        &self,
        simulator_process_running: bool,
        now: SystemTime,
    ) -> ManualReconnect {
        if !simulator_process_running {
            return ManualReconnect::SimulatorProcessNotRunning;
        }

        let Ok(_guard) = self.lifecycle_busy.try_lock() else {
            return ManualReconnect::LifecycleLockBusy;
        };

        if !self.has_native_session.load(Ordering::Acquire) {
            return ManualReconnect::NoNativeSession;
        }

        self.last_recovery_attempt_ticks
            .store(ticks_of(now), Ordering::Release);
        let session = self.session_number();
        self.request_reconnect(session, RecoveryReason::ManualRequest);
        ManualReconnect::Queued
    }

    /// Checks whether the telemetry of the aircraft went stale.
    ///
    /// A session whose telemetry stopped for ten seconds is recovered, but
    /// not more than once every thirty seconds.
    pub fn check_telemetry_watchdog(
        &self,
        simulator_process_running: bool,
        now: SystemTime,
    ) -> bool {
        if !self.is_connected() || !self.is_running() || !simulator_process_running {
            return false;
        }

        let heartbeat = self.last_aircraft_callback_ticks.load(Ordering::Acquire);
        if heartbeat == 0 {
            return false;
        }

        let age = seconds_between(ticks_of(now), heartbeat);
        if age < STALE_RECONNECT_SECONDS as f64 {
            self.stale_episode_session.store(0, Ordering::Release);
            return false;
        }

        let last_recovery = self.last_recovery_attempt_ticks.load(Ordering::Acquire);
        if last_recovery != 0
            && seconds_between(ticks_of(now), last_recovery) < RECONNECT_COOLDOWN_SECONDS as f64
        {
            return false;
        }

        self.last_recovery_attempt_ticks
            .store(ticks_of(now), Ordering::Release);

        let Ok(_guard) = self.lifecycle_busy.try_lock() else {
            return false;
        };

        if !self.is_connected() || !self.is_running() {
            return false;
        }

        let heartbeat = self.last_aircraft_callback_ticks.load(Ordering::Acquire);
        if heartbeat == 0
            || seconds_between(ticks_of(now), heartbeat) < STALE_RECONNECT_SECONDS as f64
        {
            return false;
        }

        let session = self.session_number();
        self.stale_episode_session
            .store(session as i64, Ordering::Release);
        self.request_reconnect(session, RecoveryReason::StaleAircraftTelemetry);
        true
    }

    /// The session of the current stale episode, if there is one.
    pub fn stale_episode_session(&self) -> Option<u64> {
        match self.stale_episode_session.load(Ordering::Acquire) {
            0 => None,
            session => Some(session as u64),
        }
    }

    /// Records a recovery request.
    ///
    /// A second signal while a recovery is pending is only counted as an
    /// additional signal, the first reason is kept.
    fn record_recovery_request(&self, reason: RecoveryReason) {
        let Ok(mut recovery) = self.recovery.lock() else {
            return;
        };
        if recovery.pending {
            return;
        }
        recovery.pending = true;
        recovery.reason = reason.as_str().to_owned();
        recovery.from_session = self.session_number();
        recovery.requested_at = Some(SystemTime::now());
        self.recovery_requested_count.fetch_add(1, Ordering::AcqRel);
    }

    /// Reports the progress of a pending recovery.
    ///
    /// A failed connection attempt is counted. Otherwise the original only
    /// writes to its log once a minute, which has no effect on the state.
    pub fn report_recovery_progress(&self, connection_failed: bool) {
        if connection_failed && self.recovery_status().pending {
            self.recovery_failed_connect_count
                .fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Reports a successful recovery.
    ///
    /// The recovery succeeds when a callback arrives from a session that is
    /// newer than the lost one.
    fn report_recovery_success(&self, session: u64) {
        let Ok(mut recovery) = self.recovery.lock() else {
            return;
        };
        if recovery.pending && session > recovery.from_session {
            self.recovery_succeeded_count.fetch_add(1, Ordering::AcqRel);
            recovery.pending = false;
        }
    }

    /// Builds the health snapshot of the session.
    pub fn health_snapshot(
        &self,
        simulator_process_running: bool,
        now: SystemTime,
    ) -> HealthSnapshot {
        let now_ticks = ticks_of(now);
        let heartbeat = self.last_aircraft_callback_ticks.load(Ordering::Acquire);
        let poll = self.poll_number.load(Ordering::Acquire);
        let last_poll = self.last_poll_start_ticks.load(Ordering::Acquire);
        let recovery_attempt = self.last_recovery_attempt_ticks.load(Ordering::Acquire);

        HealthSnapshot {
            session: self.session_number(),
            connected: self.is_connected(),
            running: self.is_running(),
            location_connected: self.is_location_connected(),
            simulator_process_running,
            aircraft_title: self.aircraft_title(),
            last_aircraft_callback_at: (heartbeat != 0).then_some(ticks_to_time(heartbeat)),
            aircraft_callback_age_seconds: (heartbeat != 0)
                .then_some(round_to_two(seconds_between(now_ticks, heartbeat))),
            last_location_update_at: self
                .last_location_update
                .read()
                .ok()
                .and_then(|value| *value),
            poll_count: poll,
            last_poll_start_at: (last_poll != 0).then_some(ticks_to_time(last_poll)),
            poll_age_seconds: (last_poll != 0)
                .then_some(round_to_two(seconds_between(now_ticks, last_poll))),
            last_recovery_attempt_at: (recovery_attempt != 0)
                .then_some(ticks_to_time(recovery_attempt)),
            recovery_requested_count: self.recovery_requested_count.load(Ordering::Acquire),
            recovery_succeeded_count: self.recovery_succeeded_count.load(Ordering::Acquire),
            recovery_failed_connection_attempts: self
                .recovery_failed_connect_count
                .load(Ordering::Acquire),
            recovery: self.recovery_status(),
        }
    }
}

/// The number of 100 nanosecond intervals since the Unix epoch.
///
/// The original stores its timestamps as .NET ticks. The port keeps the
/// same unit so that the ages keep the same precision.
fn ticks_of(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64 / 100)
        .unwrap_or(0)
}

/// Turns a tick count back into a time.
fn ticks_to_time(ticks: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_nanos(ticks.saturating_mul(100))
}

/// The number of seconds between two tick counts.
fn seconds_between(now: u64, earlier: u64) -> f64 {
    (now.saturating_sub(earlier)) as f64 / 10_000_000.0
}

/// Rounds a value to two decimals, the way the original rounds the ages.
fn round_to_two(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::{
        HealthSnapshot, Lifecycle, ManualReconnect, RecoveryReason, RecoveryStatus,
        CONNECTED_POLL_INTERVAL, INITIAL_RETRY_DELAY, MAXIMUM_RETRY_DELAY,
        NO_SIMULATOR_POLL_INTERVAL, RECONNECT_COOLDOWN_SECONDS, STALE_RECONNECT_SECONDS,
    };
    use std::time::{Duration, SystemTime};

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn backs_off_from_five_to_thirty_seconds() {
        assert_eq!(Lifecycle::retry_delay(1), INITIAL_RETRY_DELAY);
        assert_eq!(Lifecycle::retry_delay(2), Duration::from_secs(10));
        assert_eq!(Lifecycle::retry_delay(3), Duration::from_secs(20));
        assert_eq!(Lifecycle::retry_delay(4), MAXIMUM_RETRY_DELAY);
        assert_eq!(Lifecycle::retry_delay(9), MAXIMUM_RETRY_DELAY);
        assert_eq!(Lifecycle::retry_delay(0), INITIAL_RETRY_DELAY);
    }

    #[test]
    fn keeps_the_intervals_of_the_original() {
        assert_eq!(NO_SIMULATOR_POLL_INTERVAL, Duration::from_secs(2));
        assert_eq!(CONNECTED_POLL_INTERVAL, Duration::from_millis(500));
        assert_eq!(STALE_RECONNECT_SECONDS, 10);
        assert_eq!(RECONNECT_COOLDOWN_SECONDS, 30);
    }

    #[test]
    fn counts_the_sessions() {
        let lifecycle = Lifecycle::new();
        assert_eq!(lifecycle.session_number(), 0);
        assert_eq!(lifecycle.on_connected(), 1);
        assert_eq!(lifecycle.on_connected(), 2);
        assert_eq!(lifecycle.session_number(), 2);
        assert!(lifecycle.is_connected());
        assert!(lifecycle.is_running());
    }

    #[test]
    fn ignores_a_callback_of_an_old_session() {
        let lifecycle = Lifecycle::new();
        lifecycle.on_connected();
        lifecycle.on_connected();
        lifecycle.on_aircraft_callback(1, "Old", at(10));
        assert_eq!(lifecycle.aircraft_title(), "None");
        assert!(!lifecycle.is_location_connected());
        assert_eq!(lifecycle.operation_ready_session(), None);
    }

    #[test]
    fn publishes_the_operation_ready_session() {
        let lifecycle = Lifecycle::new();
        let session = lifecycle.on_connected();
        lifecycle.on_aircraft_callback(session, "PMDG 737", at(10));
        assert_eq!(lifecycle.operation_ready_session(), Some(session));
        assert!(lifecycle.is_location_connected());
        assert_eq!(lifecycle.aircraft_title(), "PMDG 737");
    }

    #[test]
    fn recovers_a_stale_session_after_ten_seconds() {
        let lifecycle = Lifecycle::new();
        let session = lifecycle.on_connected();
        lifecycle.on_aircraft_callback(session, "A320", at(10));

        assert!(!lifecycle.check_telemetry_watchdog(true, at(19)));
        assert!(lifecycle.check_telemetry_watchdog(true, at(21)));
        assert!(!lifecycle.is_connected());
        assert!(!lifecycle.is_running());
        assert_eq!(lifecycle.operation_ready_session(), None);
        assert_eq!(
            lifecycle.recovery_status().reason,
            RecoveryReason::StaleAircraftTelemetry.as_str()
        );
        assert_eq!(lifecycle.recovery_status().from_session, session);
    }

    #[test]
    fn waits_for_the_cooldown_before_the_next_recovery() {
        let lifecycle = Lifecycle::new();
        let session = lifecycle.on_connected();
        lifecycle.on_aircraft_callback(session, "A320", at(10));

        assert!(lifecycle.check_telemetry_watchdog(true, at(21)));
        // The session is disconnected now, so a second attempt needs a new
        // session. The cooldown applies to the recovery attempts.
        lifecycle.on_connected();
        lifecycle.on_aircraft_callback(lifecycle.session_number(), "A320", at(22));
        assert!(!lifecycle.check_telemetry_watchdog(true, at(33)));
        assert!(lifecycle.check_telemetry_watchdog(true, at(53)));
    }

    #[test]
    fn ignores_a_stale_session_when_the_simulator_is_gone() {
        let lifecycle = Lifecycle::new();
        let session = lifecycle.on_connected();
        lifecycle.on_aircraft_callback(session, "A320", at(10));
        assert!(!lifecycle.check_telemetry_watchdog(false, at(30)));
        assert!(lifecycle.is_connected());
    }

    #[test]
    fn keeps_the_first_reason_of_a_pending_recovery() {
        let lifecycle = Lifecycle::new();
        let session = lifecycle.on_connected();
        lifecycle.request_reconnect(session, RecoveryReason::StaleAircraftTelemetry);
        lifecycle.request_reconnect(session, RecoveryReason::ManualRequest);
        let status = lifecycle.recovery_status();
        assert!(status.pending);
        assert_eq!(status.reason, "stale_aircraft_telemetry");
    }

    #[test]
    fn succeeds_a_recovery_with_a_newer_session() {
        let lifecycle = Lifecycle::new();
        let session = lifecycle.on_connected();
        lifecycle.request_reconnect(session, RecoveryReason::OperationTransportFailure);
        assert!(lifecycle.recovery_status().pending);

        let next = lifecycle.on_connected();
        lifecycle.on_aircraft_callback(next, "A320", at(10));
        assert!(!lifecycle.recovery_status().pending);
        assert_eq!(
            lifecycle
                .health_snapshot(true, at(10))
                .recovery_succeeded_count,
            1
        );
    }

    #[test]
    fn counts_a_failed_connection_during_a_recovery() {
        let lifecycle = Lifecycle::new();
        let session = lifecycle.on_connected();
        lifecycle.request_reconnect(session, RecoveryReason::ManualRequest);
        lifecycle.on_connect_failed();
        let snapshot = lifecycle.health_snapshot(true, at(10));
        assert_eq!(snapshot.recovery_failed_connection_attempts, 1);
        assert_eq!(snapshot.recovery_requested_count, 1);
    }

    #[test]
    fn refuses_a_manual_reconnect_without_a_simulator() {
        let lifecycle = Lifecycle::new();
        lifecycle.on_connected();
        assert_eq!(
            lifecycle.request_manual_reconnect(false, at(10)),
            ManualReconnect::SimulatorProcessNotRunning
        );
    }

    #[test]
    fn refuses_a_manual_reconnect_without_a_session() {
        let lifecycle = Lifecycle::new();
        assert_eq!(
            lifecycle.request_manual_reconnect(true, at(10)),
            ManualReconnect::NoNativeSession
        );
    }

    #[test]
    fn queues_a_manual_reconnect() {
        let lifecycle = Lifecycle::new();
        let session = lifecycle.on_connected();
        assert_eq!(
            lifecycle.request_manual_reconnect(true, at(10)),
            ManualReconnect::Queued
        );
        assert!(!lifecycle.is_connected());
        assert_eq!(
            lifecycle.recovery_status().reason,
            RecoveryReason::ManualRequest.as_str()
        );
        assert_eq!(lifecycle.session_number(), session);
    }

    #[test]
    fn ignores_a_reconnect_of_an_old_session() {
        let lifecycle = Lifecycle::new();
        lifecycle.on_connected();
        lifecycle.on_connected();
        lifecycle.request_reconnect(1, RecoveryReason::ManualRequest);
        assert!(lifecycle.is_connected());
        assert_eq!(lifecycle.recovery_status(), RecoveryStatus::default());
    }

    #[test]
    fn clears_the_state_when_the_session_is_closed() {
        let lifecycle = Lifecycle::new();
        let session = lifecycle.on_connected();
        lifecycle.on_aircraft_callback(session, "A320", at(10));
        lifecycle.on_disconnected();
        assert!(!lifecycle.is_connected());
        assert!(!lifecycle.is_running());
        assert!(!lifecycle.is_location_connected());
        assert_eq!(lifecycle.operation_ready_session(), None);
        assert_eq!(lifecycle.aircraft_title(), "None");
    }

    #[test]
    fn counts_the_polls_and_the_transport_failures() {
        let lifecycle = Lifecycle::new();
        assert_eq!(lifecycle.begin_poll(), 1);
        assert_eq!(lifecycle.begin_poll(), 2);
        lifecycle.record_transport_failure();
        assert_eq!(lifecycle.transport_failures(), 1);
    }

    #[test]
    fn builds_the_health_snapshot() {
        let lifecycle = Lifecycle::new();
        let session = lifecycle.on_connected();
        lifecycle.begin_poll_at(at(100));
        lifecycle.on_aircraft_callback(session, "A320", at(100));
        let snapshot: HealthSnapshot = lifecycle.health_snapshot(true, at(102));
        assert_eq!(snapshot.session, session);
        assert!(snapshot.connected);
        assert!(snapshot.running);
        assert!(snapshot.location_connected);
        assert_eq!(snapshot.aircraft_title, "A320");
        assert_eq!(snapshot.poll_count, 1);
        assert_eq!(snapshot.aircraft_callback_age_seconds, Some(2.0));
        assert_eq!(snapshot.poll_age_seconds, Some(2.0));
    }

    #[test]
    fn reports_no_age_without_a_callback() {
        let lifecycle = Lifecycle::new();
        assert_eq!(lifecycle.aircraft_callback_age_seconds(at(10)), None);
        assert_eq!(lifecycle.poll_age_seconds(at(10)), None);
    }
}
