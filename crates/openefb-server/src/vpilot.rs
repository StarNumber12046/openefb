//! The vPilot bridge of the connector.
//!
//! The original connector accepts the messages of the vPilot plugin on
//! `POST /efbx/vpilot/message`, keeps the last two hundred messages of the
//! bridge and publishes them to the clients of `GET /efbx/vpilot/events`.
//!
//! The plugin runs on the same PC as the connector, so the route only
//! accepts messages from the loopback interface.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Extension, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::utc;
use super::AppState;

/// The number of messages the bridge keeps.
const MAX_MESSAGES: usize = 200;

/// The capacity of the channel of the bridge events.
const CHANNEL_CAPACITY: usize = 64;

/// The interval of the heartbeat of the bridge stream.
const HEARTBEAT: Duration = Duration::from_secs(25);

/// The largest body the bridge accepts.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// A message of the vPilot bridge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct BridgeMessage {
    /// The identifier of the message. The original counts them from one.
    pub id: i64,
    /// The kind of the message, `message` by default.
    pub kind: String,
    /// The sender of the message, `vPilot` by default.
    pub from: String,
    /// The text of the message.
    pub message: String,
    /// The callsign of the pilot.
    pub callsign: String,
    /// The moment the plugin received the message.
    #[serde(rename = "receivedUtc")]
    pub received_utc: String,
}

/// The bridge of the vPilot plugin.
pub(crate) struct VpilotBridge {
    messages: Mutex<Vec<BridgeMessage>>,
    next_id: AtomicI64,
    seen: AtomicBool,
    last_message_utc: Mutex<Option<SystemTime>>,
    last_callsign: Mutex<Option<String>>,
    last_kind: Mutex<Option<String>>,
    events: broadcast::Sender<String>,
}

impl Default for VpilotBridge {
    fn default() -> Self {
        let (events, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self {
            messages: Mutex::new(Vec::new()),
            next_id: AtomicI64::new(0),
            seen: AtomicBool::new(false),
            last_message_utc: Mutex::new(None),
            last_callsign: Mutex::new(None),
            last_kind: Mutex::new(None),
            events,
        }
    }
}

impl VpilotBridge {
    /// Records a message of the plugin.
    ///
    /// The original cleans every field, counts the messages from one, keeps
    /// the last two hundred of them and publishes the message to the clients
    /// of the event stream.
    pub(crate) fn record(&self, payload: &Value) -> Result<BridgeMessage, &'static str> {
        // The original reads the kind from `kind` and falls back to `type`
        // only when the field is missing.
        let kind = clean(
            payload.get("kind").or_else(|| payload.get("type")),
            "message",
        );
        let from = clean(payload.get("from"), "vPilot");
        let message = clean(payload.get("message"), "");
        let callsign = clean(payload.get("callsign"), "");
        let received = clean(payload.get("receivedUtc"), "");

        if message.is_empty() {
            return Err("missing_message");
        }

        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let received_utc = if received.is_empty() {
            utc::format_utc(Some(SystemTime::now())).unwrap_or_default()
        } else {
            received
        };
        let message = BridgeMessage {
            id,
            kind,
            from,
            message,
            callsign,
            received_utc,
        };

        {
            let Ok(mut messages) = self.messages.lock() else {
                return Err("vpilot_bridge_message_failed");
            };
            messages.push(message.clone());
            if messages.len() > MAX_MESSAGES {
                let excess = messages.len() - MAX_MESSAGES;
                messages.drain(..excess);
            }
        }
        self.seen.store(true, Ordering::Release);
        if let Ok(mut last) = self.last_message_utc.lock() {
            *last = Some(SystemTime::now());
        }
        if let Ok(mut last) = self.last_callsign.lock() {
            *last = Some(message.callsign.clone());
        }
        if let Ok(mut last) = self.last_kind.lock() {
            *last = Some(message.kind.clone());
        }

        self.publish(&message);
        Ok(message)
    }

    /// The messages of the bridge that are newer than the identifier.
    pub(crate) fn messages(&self, since: i64, limit: usize) -> Vec<BridgeMessage> {
        let Ok(messages) = self.messages.lock() else {
            return Vec::new();
        };
        let mut selected: Vec<BridgeMessage> = messages
            .iter()
            .filter(|message| message.id > since)
            .cloned()
            .collect();
        selected.sort_by_key(|message| message.id);
        if selected.len() > limit {
            selected.drain(..selected.len() - limit);
        }
        selected
    }

    /// The number of messages the bridge keeps.
    pub(crate) fn message_count(&self) -> usize {
        self.messages
            .lock()
            .map(|messages| messages.len())
            .unwrap_or(0)
    }

    /// Whether the plugin ever posted a message.
    pub(crate) fn seen(&self) -> bool {
        self.seen.load(Ordering::Acquire)
    }

    /// The moment of the last message of the plugin.
    pub(crate) fn last_message_utc(&self) -> Option<SystemTime> {
        self.last_message_utc.lock().ok().and_then(|last| *last)
    }

    /// The callsign of the last message of the plugin.
    pub(crate) fn last_callsign(&self) -> Option<String> {
        self.last_callsign.lock().ok().and_then(|last| last.clone())
    }

    /// The kind of the last message of the plugin.
    pub(crate) fn last_kind(&self) -> Option<String> {
        self.last_kind.lock().ok().and_then(|last| last.clone())
    }

    /// Publishes a message to the clients of the event stream.
    fn publish(&self, message: &BridgeMessage) {
        let payload = json!({
            "type": "vpilot_bridge_message",
            "message": message,
        });
        let _ = self.events.send(sse_message(&payload));
    }
}

/// Answers `POST /efbx/vpilot/message`.
///
/// The route only accepts the messages of the plugin that runs on the same
/// PC as the connector.
pub(crate) async fn message(
    State(state): State<AppState>,
    request: Request,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Response {
    let remote = connect_info.map(|Extension(ConnectInfo(address))| address.ip());
    if !remote.is_some_and(|address| address.is_loopback()) {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({
                "success": false,
                "ok": false,
                "error": "forbidden",
                "detail": "vPilot bridge messages can only be posted from this PC.",
            }),
        );
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(error) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "success": false,
                    "ok": false,
                    "error": "vpilot_bridge_message_failed",
                    "detail": error.to_string(),
                }),
            );
        }
    };
    let body = String::from_utf8_lossy(&body);
    if body.trim().is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "ok": false, "error": "empty_body" }),
        );
    }
    // The original parses the body as a JSON object.
    let Ok(payload) = serde_json::from_str::<Value>(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "ok": false, "error": "invalid_json" }),
        );
    };
    if !payload.is_object() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "ok": false, "error": "invalid_json" }),
        );
    }

    match state.vpilot.record(&payload) {
        Ok(message) => json_response(
            StatusCode::OK,
            json!({ "success": true, "ok": true, "id": message.id }),
        ),
        Err("missing_message") => json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "ok": false, "error": "missing_message" }),
        ),
        Err(_) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "ok": false,
                "error": "vpilot_bridge_message_failed",
            }),
        ),
    }
}

/// Answers `GET /efbx/vpilot/messages`.
pub(crate) async fn messages(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/vpilot/messages");
    }

    let since = query_parameter(query, "since")
        .and_then(|value| value.trim().parse::<i64>().ok())
        .unwrap_or(0);
    let limit = query_parameter(query, "limit")
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|value| value.clamp(1, MAX_MESSAGES as i64) as usize)
        .unwrap_or(MAX_MESSAGES);

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "ok": true,
            "bridgeSeen": state.vpilot.seen(),
            "lastMessageUtc": utc::format_utc(state.vpilot.last_message_utc()),
            "lastCallsign": state.vpilot.last_callsign(),
            "lastKind": state.vpilot.last_kind(),
            "messages": state.vpilot.messages(since, limit),
        }),
    )
}

/// Answers `GET /efbx/vpilot/status`.
pub(crate) async fn status(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/vpilot/status");
    }

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "ok": true,
            "mode": "vpilot-plugin-bridge",
            "postEndpoint": "/efbx/vpilot/message",
            "messagesEndpoint": "/efbx/vpilot/messages",
            "eventsEndpoint": "/efbx/vpilot/events",
            "bridgeSeen": state.vpilot.seen(),
            "lastMessageUtc": utc::format_utc(state.vpilot.last_message_utc()),
            "lastCallsign": state.vpilot.last_callsign(),
            "lastKind": state.vpilot.last_kind(),
            "messageCount": state.vpilot.message_count(),
        }),
    )
}

/// Answers `GET /efbx/vpilot/events`.
///
/// The original keeps the connection open and writes a heartbeat every
/// twenty-five seconds.
pub(crate) async fn events(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/vpilot/events");
    }

    let receiver = state.vpilot.events.subscribe();
    let initial = sse_message(&json!({
        "type": "vpilot_bridge_stream_connected",
        "connectedAt": utc::format_utc(Some(SystemTime::now())).unwrap_or_default(),
    }));

    let stream = futures_util::stream::unfold(
        EventStream {
            pending: Some(initial),
            receiver,
            heartbeat: tokio::time::interval_at(tokio::time::Instant::now() + HEARTBEAT, HEARTBEAT),
        },
        |mut state| async move {
            if let Some(pending) = state.pending.take() {
                return Some((Ok::<Bytes, std::io::Error>(Bytes::from(pending)), state));
            }
            tokio::select! {
                message = state.receiver.recv() => match message {
                    Ok(message) => Some((Ok(Bytes::from(message)), state)),
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        Some((Ok(Bytes::new()), state))
                    }
                    Err(broadcast::error::RecvError::Closed) => None,
                },
                _ = state.heartbeat.tick() => Some((Ok(Bytes::from(heartbeat())), state)),
            }
        },
    );

    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

/// The state of the stream of the bridge events.
struct EventStream {
    pending: Option<String>,
    receiver: broadcast::Receiver<String>,
    heartbeat: tokio::time::Interval,
}

/// The heartbeat of the stream of the bridge events.
fn heartbeat() -> String {
    format!(
        ": vpilot heartbeat {}\n\n",
        utc::format_utc(Some(SystemTime::now())).unwrap_or_default()
    )
}

/// The frame of an event of the bridge stream.
fn sse_message(payload: &Value) -> String {
    let json = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_owned());
    format!("data: {json}\n\n")
}

/// The value of a query parameter.
fn query_parameter(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return Some(percent_decode(value));
        }
    }
    None
}

/// Decodes the percent escapes of a query parameter.
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let escape = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
            if let Some(byte) = escape.and_then(|escape| u8::from_str_radix(escape, 16).ok()) {
                decoded.push(byte);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Cleans the text of a field of the bridge.
///
/// The original falls back to the default when the field is missing or
/// blank, and trims the value otherwise.
fn clean(value: Option<&Value>, fallback: &str) -> String {
    let text = super::json_text(value);
    let text = text.trim();
    if text.is_empty() {
        fallback.to_owned()
    } else {
        text.to_owned()
    }
}

/// A JSON response of the bridge.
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

#[cfg(test)]
mod tests {
    use super::{clean, percent_decode, query_parameter, VpilotBridge};
    use serde_json::json;

    #[test]
    fn cleans_the_fields_of_a_message() {
        assert_eq!(clean(None, "message"), "message");
        assert_eq!(clean(Some(&json!("  ")), "message"), "message");
        assert_eq!(clean(Some(&json!(" radio ")), "message"), "radio");
        assert_eq!(clean(Some(&json!(7)), "message"), "7");
    }

    #[test]
    fn reads_the_query_parameters() {
        assert_eq!(
            query_parameter(Some("since=12&limit=5"), "limit"),
            Some("5".to_owned())
        );
        assert_eq!(query_parameter(Some("since=12"), "limit"), None);
        assert_eq!(query_parameter(None, "since"), None);
    }

    #[test]
    fn decodes_the_escapes_of_a_query_parameter() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("plain"), "plain");
    }

    #[test]
    fn keeps_the_last_two_hundred_messages() {
        let bridge = VpilotBridge::default();
        for index in 0..250 {
            bridge
                .record(&json!({ "message": format!("message {index}") }))
                .expect("record the message");
        }
        assert_eq!(bridge.message_count(), 200);
        let messages = bridge.messages(0, 200);
        assert_eq!(messages.first().map(|message| message.id), Some(51));
        assert_eq!(messages.last().map(|message| message.id), Some(250));
    }

    #[test]
    fn refuses_a_message_without_text() {
        let bridge = VpilotBridge::default();
        assert_eq!(
            bridge.record(&json!({ "kind": "radio" })),
            Err("missing_message")
        );
        assert!(!bridge.seen());
        assert_eq!(bridge.message_count(), 0);
    }

    #[test]
    fn counts_the_messages_from_one() {
        let bridge = VpilotBridge::default();
        let first = bridge
            .record(&json!({ "message": "first" }))
            .expect("record the message");
        let second = bridge
            .record(&json!({ "message": "second" }))
            .expect("record the message");
        assert_eq!(first.id, 1);
        assert_eq!(second.id, 2);
        assert_eq!(first.kind, "message");
        assert_eq!(first.from, "vPilot");
        assert!(first.received_utc.ends_with('Z'));
    }
}
