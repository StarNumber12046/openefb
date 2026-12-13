//! The client of the Remote API v2 of GSX.
//!
//! The original connector keeps a WebSocket to Couatl open while the
//! simulator and GSX run. It sends a frame for every command and reads a
//! frame for every answer, every change of the state and every message of
//! the menu.
//!
//! The port keeps the same session: it connects to the port of the remote
//! server of GSX, subscribes to the channels of the state, the prompts and
//! the toasts, and it reconnects when the session breaks.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio_tungstenite::tungstenite::Message;

use crate::sim_probe;

use super::protocol::{
    apply_snapshot_patch, find_service, is_result_frame, result_from_frame, CommandResult,
};

/// The time that the connector waits for the answer of a command.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// The time that the connector waits for the connection to GSX.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(12);

/// The delay between two attempts to reach GSX.
const RECONNECT_DELAY: Duration = Duration::from_secs(2);

/// The time that the connector waits for a fresh state of GSX.
///
/// The original waits ten seconds for the state that GSX pushes after a
/// request and then gives up.
const REFRESH_DEADLINE: Duration = Duration::from_secs(10);

/// The name of the process of GSX.
const COUATL_PROCESS_PREFIX: &str = "couatl64_MSFS";

/// The settings that the connector applies before every command.
///
/// The original reapplies them before every command that is not a setting or
/// a handler, so that GSX does not push back the aircraft or refuel it with
/// its own fuel system while eBrief drives the operation.
const SESSION_SETTINGS: &[(&str, i64)] = &[
    ("pushback_on_boarding", 0),
    ("detect_custom_refuel", 0),
    ("disable_rear_stairs", 1),
    ("refuel_always_progressive", 1),
];

/// The flags of the automation of GSX that eBrief owns.
///
/// The original writes these variables to the simulator before it sends a
/// command to GSX, so that GSX does not open the doors, refuel the aircraft,
/// load the payload or connect the ground equipment on its own.
const AUTOMATION_FLAGS: &[&str] = &[
    "L:FSDT_GSX_AUTOMATION_DOORS",
    "L:FSDT_GSX_AUTOMATION_FUEL",
    "L:FSDT_GSX_AUTOMATION_PAYLOAD",
    "L:FSDT_GSX_AUTOMATION_GROUND_EQUIP",
    "L:FSDT_GSX_SET_LOADERS_STAY_UNTIL_DEPARTURE",
];

/// The state of the session with GSX.
///
/// The original keeps the state of the session in static fields and copies
/// them into the answer of the route of the state.
#[derive(Debug, Clone, Default)]
struct SessionState {
    /// Whether the session exists.
    connected: bool,
    /// Whether GSX itself runs.
    gsx_running: bool,
    /// The number of the session. It grows with every connection.
    session_generation: u64,
    /// The port of the remote server of GSX.
    port: u16,
    /// The time of the connection in the round-trip format of the original.
    connected_at: Option<String>,
    /// The time of the last message in the round-trip format of the original.
    last_message_at: Option<String>,
    /// The message of the last failure.
    last_error: String,
    /// The greeting of GSX.
    hello: Option<Value>,
    /// The state of GSX.
    snapshot: Option<Value>,
    /// The number of the state of GSX.
    ///
    /// The original counts the states of GSX, so that it knows when GSX sent
    /// a fresh state after a request.
    snapshot_version: u64,
}

impl SessionState {
    /// The answer of the route of the state.
    ///
    /// The original names the fields of the answer after the fields of its
    /// structure, because the frontend of efbX reads `Available` and
    /// `Connected`.
    fn to_json(&self) -> Value {
        let menu_shown = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.get("menuShown"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let refueling = find_service(self.snapshot.as_ref(), "Refueling");
        json!({
            "Available": self.connected && self.snapshot.is_some(),
            "Connected": self.connected,
            "GsxRunning": self.gsx_running,
            "SessionGeneration": self.session_generation,
            "Port": self.port,
            "ConnectedAtUtc": self.connected_at.clone().unwrap_or_default(),
            "LastMessageUtc": self.last_message_at.clone().unwrap_or_default(),
            "LastError": self.last_error.clone(),
            "Hello": self.hello.clone().unwrap_or(Value::Null),
            "Snapshot": self.snapshot.clone().unwrap_or(Value::Null),
            "MenuShown": menu_shown,
            "Message": self
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.get("message"))
                .cloned()
                .unwrap_or(Value::Null),
            "Receipt": self
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.get("receipt"))
                .cloned()
                .unwrap_or(Value::Null),
            "Refueling": refueling.unwrap_or(Value::Null),
        })
    }
}

/// The service of the Remote API v2 of GSX.
///
/// The service owns the session with GSX and the commands that wait for an
/// answer.
#[derive(Clone)]
pub struct GsxService {
    inner: Arc<Inner>,
}

/// The state that the service shares between its tasks.
struct Inner {
    /// The state of the session.
    state: RwLock<SessionState>,
    /// The commands that wait for an answer.
    pending: RwLock<HashMap<String, oneshot::Sender<Value>>>,
    /// The channel that reaches the task of the session.
    frames: RwLock<Option<mpsc::UnboundedSender<Value>>>,
    /// The number of the commands of the process.
    sequence: AtomicU64,
    /// Whether the task of the session runs.
    started: AtomicBool,
    /// The gate that serialises the commands, like the gate of the original.
    gate: Mutex<()>,
    /// Whether GSX should refuel the aircraft with its own fuel system.
    default_refueling: AtomicBool,
    /// The address of the remote server of GSX.
    ///
    /// The original reads the port of the server of GSX from the settings of
    /// the addons of Couatl. The seam lets the tests of the connector speak
    /// with a fake server of GSX.
    endpoint: RwLock<Option<String>>,
    /// Whether the simulator and GSX run.
    ///
    /// The original only connects to GSX when the simulator and GSX run. The
    /// seam lets the tests of the connector speak with a fake server of GSX
    /// without a simulator.
    prerequisites: RwLock<Option<bool>>,
    /// The operations on the aircraft.
    ///
    /// The original writes the flags of the automation of GSX through the
    /// SimConnect session before it sends a command to GSX.
    aircraft_ops: RwLock<Option<crate::aircraft_ops::AircraftOpsSlot>>,
    /// The progress of the departure.
    ///
    /// The original keeps the progress of the departure in static fields and
    /// publishes it with the state of GSX.
    departure: super::departure::DepartureStore,
    /// The state of the simulator.
    ///
    /// The original reads the speed of the aircraft and the state of the
    /// parking brake from the state of the simulator when it publishes the
    /// progress of the departure.
    sim_state: RwLock<Option<Arc<crate::sim_state::SimStateStore>>>,
}

impl Default for GsxService {
    fn default() -> Self {
        Self::new()
    }
}

impl GsxService {
    /// Builds a service without a session.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                state: RwLock::new(SessionState::default()),
                pending: RwLock::new(HashMap::new()),
                frames: RwLock::new(None),
                sequence: AtomicU64::new(0),
                started: AtomicBool::new(false),
                gate: Mutex::new(()),
                default_refueling: AtomicBool::new(false),
                endpoint: RwLock::new(None),
                prerequisites: RwLock::new(None),
                aircraft_ops: RwLock::new(None),
                departure: super::departure::DepartureStore::new(),
                sim_state: RwLock::new(None),
            }),
        }
    }

    /// Overrides the address of the remote server of GSX.
    ///
    /// The original connects to the port that the addons of Couatl name. The
    /// seam lets the tests of the connector speak with a fake server of GSX.
    pub fn set_endpoint(&self, endpoint: Option<String>) {
        if let Ok(mut slot) = self.inner.endpoint.write() {
            *slot = endpoint;
        }
    }

    /// Overrides the check of the processes of the simulator and of GSX.
    ///
    /// The original only connects to GSX when the simulator and GSX run. The
    /// seam lets the tests of the connector speak with a fake server of GSX
    /// without a simulator.
    pub fn set_prerequisites_satisfied(&self, satisfied: Option<bool>) {
        if let Ok(mut slot) = self.inner.prerequisites.write() {
            *slot = satisfied;
        }
    }

    /// Puts the operations on the aircraft into the service.
    ///
    /// The original writes the flags of the automation of GSX through the
    /// SimConnect session of the connector. The service needs the same seam,
    /// because it drives GSX.
    pub fn set_aircraft_ops(&self, slot: crate::aircraft_ops::AircraftOpsSlot) {
        if let Ok(mut configured) = self.inner.aircraft_ops.write() {
            *configured = Some(slot);
        }
    }

    /// Puts the state of the simulator into the service.
    ///
    /// The original reads the speed of the aircraft and the state of the
    /// parking brake from the state of the simulator when it publishes the
    /// progress of the departure.
    pub fn set_sim_state(&self, store: Arc<crate::sim_state::SimStateStore>) {
        if let Ok(mut configured) = self.inner.sim_state.write() {
            *configured = Some(store);
        }
    }

    /// The progress of the departure.
    pub fn departure(&self) -> super::departure::DepartureStore {
        self.inner.departure.clone()
    }

    /// Starts the session when it does not run yet.
    ///
    /// The original starts the client when a route needs it, so that the
    /// connector does not talk to GSX before the simulator runs.
    pub fn ensure_started(&self) {
        if self
            .inner
            .started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let service = self.clone();
        tokio::spawn(async move {
            service.run().await;
        });
    }

    /// The state of the session.
    ///
    /// The original publishes the progress of the departure with the state of
    /// GSX, because the frontend of efbX reads both.
    pub fn state(&self) -> Value {
        let Ok(state) = self.inner.state.read() else {
            return json!({ "Available": false, "Connected": false });
        };
        let (ground_speed, parking_brake_set) = self.location();
        self.inner
            .departure
            .update(state.connected, state.snapshot.as_ref(), ground_speed);
        let mut document = state.to_json();
        document["departureProgress"] = self.inner.departure.payload(
            state.connected,
            state.snapshot.as_ref(),
            parking_brake_set,
            ground_speed,
        );
        document
    }

    /// The speed of the aircraft and the state of the parking brake.
    fn location(&self) -> (f64, bool) {
        let Ok(store) = self.inner.sim_state.read() else {
            return (0.0, false);
        };
        let Some(store) = store.as_ref() else {
            return (0.0, false);
        };
        let snapshot = store.snapshot();
        (
            snapshot.location.ground_speed,
            snapshot.location.parking_brake_set,
        )
    }

    /// Whether the session with GSX exists.
    pub fn is_connected(&self) -> bool {
        self.inner
            .state
            .read()
            .map(|state| state.connected)
            .unwrap_or(false)
    }

    /// Whether GSX itself runs.
    pub fn is_gsx_running(&self) -> bool {
        self.inner
            .state
            .read()
            .map(|state| state.gsx_running)
            .unwrap_or(false)
    }

    /// Whether the greeting of GSX names the given capability.
    pub fn has_capability(&self, capability: &str) -> bool {
        self.inner
            .state
            .read()
            .ok()
            .and_then(|state| state.hello.clone())
            .and_then(|hello| hello.get("capabilities").cloned())
            .and_then(|capabilities| capabilities.as_array().cloned())
            .map(|capabilities| {
                capabilities.iter().any(|value| {
                    value
                        .as_str()
                        .is_some_and(|value| value.eq_ignore_ascii_case(capability))
                })
            })
            .unwrap_or(false)
    }

    /// Whether the state of GSX names the aircraft.
    ///
    /// The original needs this context before it may change the fuel system
    /// of the aircraft.
    pub fn has_aircraft_context(&self) -> bool {
        self.inner
            .state
            .read()
            .ok()
            .and_then(|state| state.snapshot.clone())
            .and_then(|snapshot| snapshot.get("handlerData").cloned())
            .and_then(|handler| handler.get("aircraft").cloned())
            .is_some_and(|aircraft| aircraft.is_object())
    }

    /// The state of GSX.
    pub fn snapshot(&self) -> Option<Value> {
        self.inner
            .state
            .read()
            .ok()
            .and_then(|state| state.snapshot.clone())
    }

    /// The greeting of GSX.
    pub fn hello(&self) -> Option<Value> {
        self.inner
            .state
            .read()
            .ok()
            .and_then(|state| state.hello.clone())
    }

    /// The message of the last failure of the session.
    pub fn last_error(&self) -> String {
        self.inner
            .state
            .read()
            .map(|state| state.last_error.clone())
            .unwrap_or_default()
    }

    /// Whether GSX should refuel the aircraft with its own fuel system.
    ///
    /// The original asks for the default fuel system of GSX when the aircraft
    /// lets GSX fill the tanks, which is the case for the A350 of iniBuilds.
    pub fn set_default_refueling(&self, enabled: bool) {
        self.inner
            .default_refueling
            .store(enabled, Ordering::Relaxed);
    }

    /// Whether GSX should refuel the aircraft with its own fuel system.
    pub fn default_refueling(&self) -> bool {
        self.inner.default_refueling.load(Ordering::Relaxed)
    }

    /// Sends a command to GSX and waits for its answer.
    ///
    /// The original reapplies the settings of the session before every
    /// command, so that GSX does not change the behaviour of the operation
    /// while eBrief drives it.
    pub async fn send_command(&self, verb: &str, args: Option<Value>) -> CommandResult {
        if verb.eq_ignore_ascii_case("state.get") {
            return self.send_command_core(verb, args).await;
        }

        let _gate = self.inner.gate.lock().await;

        let args = self.normalise_settings(verb, args);
        if !self.is_connected() {
            return self.send_command_core(verb, args).await;
        }

        // The original disables the automation of GSX before it touches the
        // session of GSX, whatever the command is.
        if let Err(error) = self.disable_aircraft_automation().await {
            return self.session_settings_failed(verb, error);
        }

        // The original skips the settings of the session for a setting and
        // for a handler, because those commands are the settings themselves.
        if !verb.eq_ignore_ascii_case("settings.set") && !verb.eq_ignore_ascii_case("handler.set") {
            for (key, value) in SESSION_SETTINGS {
                let configured = self
                    .send_command_core("settings.set", Some(json!({ "key": key, "value": value })))
                    .await;
                if !configured.success {
                    return self.session_settings_failed(
                        verb,
                        format!(
                            "GSX setting '{key}' could not be reapplied: {}",
                            configured.error
                        ),
                    );
                }
            }

            if !self.has_aircraft_context() || !self.has_capability("handlerSet") {
                return self.session_settings_failed(
                    verb,
                    "GSX aircraft configuration is not available yet. Please retry when GSX is ready."
                        .to_owned(),
                );
            }

            let refueling = self
                .send_command_core(
                    "handler.set",
                    Some(json!({
                        "target": "aircraft",
                        "name": "refueling",
                        "value": self.default_refueling(),
                    })),
                )
                .await;
            if !refueling.success {
                return self.session_settings_failed(
                    verb,
                    format!(
                        "GSX refuelling mode could not be reapplied: {}",
                        refueling.error
                    ),
                );
            }

            // The original disables the automation of GSX once more, because
            // the handler of the aircraft may have changed it.
            if let Err(error) = self.disable_aircraft_automation().await {
                return self.session_settings_failed(verb, error);
            }
        }

        self.send_command_core(verb, args).await
    }

    /// Disables the automation of GSX for the order of eBrief.
    ///
    /// The original writes the flags of the automation of GSX to the
    /// simulator, so that GSX leaves the doors, the fuel, the payload and the
    /// ground equipment of the aircraft to eBrief.
    async fn disable_aircraft_automation(&self) -> Result<(), String> {
        let Some(slot) = self.aircraft_ops() else {
            return Err("SimConnect is not connected.".to_owned());
        };
        let Some(ops) = slot.get() else {
            return Err("SimConnect is not connected.".to_owned());
        };
        for name in AUTOMATION_FLAGS {
            ops.set_local_variable(name, 0.0).await?;
        }
        Ok(())
    }

    /// The operations on the aircraft.
    fn aircraft_ops(&self) -> Option<crate::aircraft_ops::AircraftOpsSlot> {
        self.inner
            .aircraft_ops
            .read()
            .ok()
            .and_then(|slot| slot.clone())
    }

    /// Forces the values of the settings that eBrief owns.
    ///
    /// The original forces the value of `detect_custom_refuel` and of
    /// `disable_rear_stairs`, so that the frontend cannot change them.
    fn normalise_settings(&self, verb: &str, args: Option<Value>) -> Option<Value> {
        if !verb.eq_ignore_ascii_case("settings.set") {
            return args;
        }
        let Some(args) = args else {
            return args;
        };
        let Some(key) = args.get("key").and_then(Value::as_str).map(str::to_owned) else {
            return Some(args);
        };
        let mut args = args;
        if key.eq_ignore_ascii_case("detect_custom_refuel") {
            args["value"] = json!(0);
        } else if key.eq_ignore_ascii_case("disable_rear_stairs") {
            args["value"] = json!(1);
        }
        Some(args)
    }

    /// The result of a command that was not sent because the settings of the
    /// session could not be reapplied.
    fn session_settings_failed(&self, verb: &str, message: String) -> CommandResult {
        let (connected, port) = self
            .inner
            .state
            .read()
            .map(|state| (state.connected, state.port))
            .unwrap_or((false, 0));
        CommandResult {
            success: false,
            sent: false,
            connected,
            port,
            id: String::new(),
            verb: verb.to_owned(),
            error: format!(
                "GSX command was not sent because session settings could not be reapplied: {message}"
            ),
            code: "session_settings_failed".to_owned(),
            payload: None,
            raw: None,
        }
    }

    /// Sends a command to GSX and waits for its answer.
    ///
    /// This is the core of the original, which writes the frame, waits thirty
    /// seconds for the answer and reports the failure of the session in the
    /// code of the result.
    async fn send_command_core(&self, verb: &str, args: Option<Value>) -> CommandResult {
        self.ensure_started();

        let id = format!(
            "efbx-{}",
            self.inner.sequence.fetch_add(1, Ordering::Relaxed) + 1
        );
        let (connected, port) = self
            .inner
            .state
            .read()
            .map(|state| (state.connected, state.port))
            .unwrap_or((false, 0));
        let mut result = CommandResult {
            connected,
            port,
            id: id.clone(),
            verb: verb.to_owned(),
            ..CommandResult::default()
        };

        let Some(frames) = self
            .inner
            .frames
            .read()
            .ok()
            .and_then(|frames| frames.clone())
        else {
            result.code = "not_connected".to_owned();
            result.error = "GSX Remote API v2 is not connected.".to_owned();
            return result;
        };

        let mut frame = json!({
            "type": "command",
            "id": id,
            "verb": verb,
        });
        if let Some(args) = args {
            frame["args"] = args;
        }

        let (reply, wait) = oneshot::channel();
        if let Ok(mut pending) = self.inner.pending.write() {
            pending.insert(id.clone(), reply);
        }
        if frames.send(frame).is_err() {
            self.forget(&id);
            result.code = "send_failed".to_owned();
            result.error = "GSX Remote API v2 disconnected.".to_owned();
            return result;
        }
        result.sent = true;

        match tokio::time::timeout(COMMAND_TIMEOUT, wait).await {
            Err(_) => {
                self.forget(&id);
                result.success = false;
                result.code = "timeout".to_owned();
                result.error =
                    "GSX Remote API v2 command timed out waiting for a result.".to_owned();
                result
            }
            Ok(Err(_)) => {
                self.forget(&id);
                result.success = false;
                result.code = "send_failed".to_owned();
                result.error = "GSX Remote API v2 disconnected.".to_owned();
                result
            }
            Ok(Ok(frame)) => result_from_frame(result, &frame),
        }
    }

    /// Asks GSX for a new state.
    ///
    /// The original asks for the state before it reads the state of a
    /// service, because the state of GSX changes between two answers.
    pub async fn refresh_state(&self) -> CommandResult {
        self.send_command("state.get", None).await
    }

    /// Asks GSX for a fresh state and waits for it.
    ///
    /// The original asks GSX for the state and then waits for the state that
    /// GSX pushes after the request, because the answer of the command does
    /// not carry the state of the services. It waits ten seconds and gives
    /// up when GSX does not send a fresh state.
    pub async fn refresh_snapshot(&self) -> Result<(), String> {
        let connected = self
            .inner
            .state
            .read()
            .map(|state| state.connected)
            .unwrap_or(false);
        if !connected {
            return Err("GSX is disconnected; cannot confirm current gate.".to_owned());
        }
        let version = self
            .inner
            .state
            .read()
            .map(|state| state.snapshot_version)
            .unwrap_or(0);

        let result = self.send_command("state.get", Some(json!({}))).await;
        if !result.success {
            return Err(format!("Could not refresh GSX state: {}", result.error));
        }

        let deadline = Instant::now() + REFRESH_DEADLINE;
        while Instant::now() < deadline {
            let fresh = self
                .inner
                .state
                .read()
                .map(|state| state.snapshot_version > version)
                .unwrap_or(false);
            if fresh {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(
            "GSX did not send a fresh snapshot. The order was stopped before requesting equipment."
                .to_owned(),
        )
    }

    /// Forgets a command that will not answer.
    fn forget(&self, id: &str) {
        if let Ok(mut pending) = self.inner.pending.write() {
            pending.remove(id);
        }
    }

    /// Keeps the session with GSX open.
    async fn run(&self) {
        loop {
            if !self.prerequisites_running() {
                tokio::time::sleep(RECONNECT_DELAY).await;
                continue;
            }

            let port = sim_probe::couatl_addons_snapshot().remote_server_port;
            let port = u16::try_from(port).unwrap_or(8744);
            let address = self
                .inner
                .endpoint
                .read()
                .ok()
                .and_then(|endpoint| endpoint.clone())
                .unwrap_or_else(|| format!("ws://127.0.0.1:{port}"));
            let connection = tokio::time::timeout(CONNECT_TIMEOUT, connect(&address)).await;
            let socket = match connection {
                Ok(Ok(socket)) => socket,
                Ok(Err(error)) => {
                    self.record_error(&error);
                    tokio::time::sleep(RECONNECT_DELAY).await;
                    continue;
                }
                Err(_) => {
                    self.record_error("GSX Remote connection/startup timed out; reconnecting.");
                    tokio::time::sleep(RECONNECT_DELAY).await;
                    continue;
                }
            };

            self.opened(port);
            if let Err(error) = self.serve(socket).await {
                self.record_error(&error);
            }
            self.closed();
            tokio::time::sleep(RECONNECT_DELAY).await;
        }
    }

    /// Whether the simulator and GSX run.
    ///
    /// The original only connects to GSX when the simulator runs and the
    /// process of Couatl exists.
    fn prerequisites_running(&self) -> bool {
        if let Ok(override_state) = self.inner.prerequisites.read() {
            if let Some(satisfied) = *override_state {
                return satisfied;
            }
        }
        crate::sim_bridge::is_simulator_process_running()
            && sim_probe::is_process_running_with_prefix(COUATL_PROCESS_PREFIX)
    }

    /// Notes that the session exists.
    fn opened(&self, port: u16) {
        if let Ok(mut state) = self.inner.state.write() {
            state.connected = true;
            state.session_generation += 1;
            state.port = port;
            state.connected_at = Some(now_utc());
            state.last_message_at = None;
            state.last_error.clear();
            state.hello = None;
            state.snapshot = None;
        }
        // The original forgets the progress of the departure when the
        // session with GSX begins again, but keeps the departure of an
        // aircraft that left the stand without GSX.
        self.inner.departure.reset(true);
    }

    /// Notes that the session ended.
    fn closed(&self) {
        if let Ok(mut state) = self.inner.state.write() {
            state.connected = false;
            state.gsx_running = false;
            state.connected_at = None;
            state.last_message_at = None;
            state.hello = None;
            state.snapshot = None;
        }
        if let Ok(mut frames) = self.inner.frames.write() {
            *frames = None;
        }
        self.fail_pending();
    }

    /// Notes the message of a failure.
    fn record_error(&self, message: &str) {
        if let Ok(mut state) = self.inner.state.write() {
            state.last_error = message.to_owned();
        }
    }

    /// Fails the commands that wait for an answer.
    fn fail_pending(&self) {
        if let Ok(mut pending) = self.inner.pending.write() {
            for (_, reply) in pending.drain() {
                let _ = reply.send(json!({
                    "error": { "code": "disconnected", "message": "GSX Remote API v2 disconnected." }
                }));
            }
        }
    }

    /// Reads the frames of the session until it breaks.
    async fn serve(
        &self,
        socket: tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) -> Result<(), String> {
        let (mut sink, mut stream) = socket.split();
        let (frames, mut receiver) = mpsc::unbounded_channel::<Value>();
        if let Ok(mut slot) = self.inner.frames.write() {
            *slot = Some(frames.clone());
        }

        // The original subscribes to the state, the prompts and the toasts of
        // GSX when the session opens.
        let subscribe = json!({
            "type": "subscribe",
            "channels": [ "state", "prompts", "toasts" ],
        });
        sink.send(Message::Text(subscribe.to_string().into()))
            .await
            .map_err(|error| error.to_string())?;

        loop {
            tokio::select! {
                frame = receiver.recv() => {
                    let Some(frame) = frame else {
                        break;
                    };
                    sink.send(Message::Text(frame.to_string().into()))
                        .await
                        .map_err(|error| error.to_string())?;
                }
                message = stream.next() => {
                    let Some(message) = message else {
                        break;
                    };
                    match message {
                        Ok(Message::Text(text)) => {
                            self.handle_frame(&text);
                        }
                        Ok(Message::Binary(bytes)) => {
                            if let Ok(text) = String::from_utf8(bytes.to_vec()) {
                                self.handle_frame(&text);
                            }
                        }
                        Ok(Message::Close(_)) => break,
                        Ok(_) => {}
                        Err(error) => return Err(error.to_string()),
                    }
                }
            }
        }
        Ok(())
    }

    /// Reads one frame of GSX.
    fn handle_frame(&self, text: &str) {
        let Ok(frame) = serde_json::from_str::<Value>(text) else {
            self.record_error("Could not parse GSX v2 frame.");
            return;
        };
        let frame_type = frame
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();

        if let Ok(mut state) = self.inner.state.write() {
            state.last_message_at = Some(now_utc());
        }

        if is_result_frame(&frame_type, &frame) {
            let id = frame
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let reply = self
                .inner
                .pending
                .write()
                .ok()
                .and_then(|mut pending| pending.remove(&id));
            if let Some(reply) = reply {
                let _ = reply.send(frame);
            }
            return;
        }

        let Ok(mut state) = self.inner.state.write() else {
            return;
        };
        match frame_type.to_ascii_lowercase().as_str() {
            "hello" => {
                state.hello = Some(frame.clone());
                if let Some(running) = frame.get("gsxRunning").and_then(Value::as_bool) {
                    state.gsx_running = running;
                }
            }
            "snapshot" => {
                state.snapshot = Some(frame.clone());
                state.snapshot_version += 1;
            }
            "patch" => {
                let path = frame
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if path.trim().is_empty() {
                    return;
                }
                let snapshot = state
                    .snapshot
                    .get_or_insert_with(|| json!({ "type": "snapshot" }));
                apply_snapshot_patch(snapshot, &path, frame.get("value"));
                state.snapshot_version += 1;
            }
            "event" => {
                let topic = frame
                    .get("topic")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if topic.eq_ignore_ascii_case("engine") {
                    state.gsx_running = frame
                        .get("gsxRunning")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                }
            }
            _ => {}
        }
    }
}

/// Connects to the remote server of GSX.
async fn connect(
    address: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    String,
> {
    let (socket, _) = tokio_tungstenite::connect_async(address)
        .await
        .map_err(|error| error.to_string())?;
    Ok(socket)
}

/// The current time in the round-trip format of the original.
///
/// The original writes the times of the session with the format `o` of the
/// round-trip date and time of the managed code.
fn now_utc() -> String {
    crate::utc::format_utc(Some(std::time::SystemTime::now())).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{GsxService, SessionState};
    use serde_json::json;

    #[test]
    fn reports_that_the_session_is_not_available() {
        let service = GsxService::new();
        let state = service.state();
        assert_eq!(state["Available"], json!(false));
        assert_eq!(state["Connected"], json!(false));
        assert_eq!(state["GsxRunning"], json!(false));
    }

    #[test]
    fn names_the_fields_of_the_state_after_the_original() {
        let state = SessionState {
            connected: true,
            gsx_running: true,
            port: 8744,
            snapshot: Some(json!({ "menuShown": true })),
            ..SessionState::default()
        };
        let document = state.to_json();
        assert_eq!(document["Available"], json!(true));
        assert_eq!(document["Connected"], json!(true));
        assert_eq!(document["GsxRunning"], json!(true));
        assert_eq!(document["Port"], json!(8744));
        assert_eq!(document["MenuShown"], json!(true));
        assert_eq!(document["Snapshot"]["menuShown"], json!(true));
    }

    #[test]
    fn forces_the_values_of_the_settings_that_ebrief_owns() {
        let service = GsxService::new();
        let args = service.normalise_settings(
            "settings.set",
            Some(json!({ "key": "detect_custom_refuel", "value": 1 })),
        );
        assert_eq!(args.unwrap()["value"], json!(0));

        let args = service.normalise_settings(
            "settings.set",
            Some(json!({ "key": "disable_rear_stairs", "value": 0 })),
        );
        assert_eq!(args.unwrap()["value"], json!(1));

        let args = service.normalise_settings(
            "settings.set",
            Some(json!({ "key": "pushback_on_boarding", "value": 1 })),
        );
        assert_eq!(args.unwrap()["value"], json!(1));
    }
}
