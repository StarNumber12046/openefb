//! The settings stream of the original connector.
//!
//! `/efbx/settings/events` is the event stream of the frontend. The original
//! greets every client, publishes the settings of the account and the state
//! of the background and then keeps the connection alive with a heartbeat.

use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::utc;
use super::AppState;

/// The capacity of the channel of the settings events.
const CHANNEL_CAPACITY: usize = 64;

/// The interval of the heartbeat of the settings stream.
const HEARTBEAT: Duration = Duration::from_secs(25);

/// The broadcast of the settings events.
#[derive(Clone)]
pub(crate) struct SettingsEvents {
    sender: broadcast::Sender<String>,
}

impl Default for SettingsEvents {
    fn default() -> Self {
        let (sender, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self { sender }
    }
}

impl SettingsEvents {
    /// Publishes an event to every connected client.
    pub(crate) fn publish(&self, payload: &Value) {
        let _ = self.sender.send(sse_message(payload));
    }

    fn subscribe(&self) -> broadcast::Receiver<String> {
        self.sender.subscribe()
    }
}

/// The frame of an event of the settings stream.
pub(crate) fn sse_message(payload: &Value) -> String {
    let json = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_owned());
    format!("data: {json}\n\n")
}

/// The payload of the event that reports the changed settings.
pub(crate) fn settings_changed_payload(settings: Value) -> Value {
    json!({
        "type": "settings_json_changed",
        "settings": settings,
        "changedAt": utc::format_utc(Some(std::time::SystemTime::now())).unwrap_or_default(),
    })
}

/// The response of `GET /efbx/settings/events`.
///
/// The original keeps the connection open and writes a heartbeat every twenty
/// five seconds.
pub(crate) async fn settings_events(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/settings/events");
    }

    let events = state.settings_events.clone();
    let receiver = events.subscribe();

    let mut initial = String::new();
    initial.push_str(&sse_message(&json!({
        "type": "settings_stream_connected",
        "connectedAt": utc::format_utc(Some(std::time::SystemTime::now())).unwrap_or_default(),
    })));
    if let Some(settings) = state.client_safe_settings() {
        initial.push_str(&sse_message(&settings_changed_payload(settings)));
    }
    state.refresh_background_selection();
    initial.push_str(&sse_message(&state.background_state_payload()));

    let stream = futures_util::stream::unfold(
        SettingsStream {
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

/// The state of the stream of the settings events.
struct SettingsStream {
    pending: Option<String>,
    receiver: broadcast::Receiver<String>,
    heartbeat: tokio::time::Interval,
}

/// The heartbeat of the settings stream.
fn heartbeat() -> String {
    format!(
        ": heartbeat {}\n\n",
        utc::format_utc(Some(std::time::SystemTime::now())).unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::{settings_changed_payload, sse_message};
    use serde_json::json;

    #[test]
    fn writes_the_frame_of_an_event() {
        assert_eq!(
            sse_message(&json!({ "type": "settings_stream_connected" })),
            "data: {\"type\":\"settings_stream_connected\"}\n\n"
        );
    }

    #[test]
    fn writes_the_event_of_the_changed_settings() {
        let payload = settings_changed_payload(json!({ "root": { "loggedInUserID": "5374" } }));
        assert_eq!(payload["type"], "settings_json_changed");
        assert_eq!(payload["settings"]["root"]["loggedInUserID"], "5374");
        assert!(payload["changedAt"].as_str().unwrap().ends_with('Z'));
    }
}
