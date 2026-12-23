//! Local WebSocket endpoint for the connector's live pilot presence.

use crate::{db, State};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State as AxumState,
    },
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};

/// Accepts the same authenticated WebSocket protocol as the efbX presence
/// service. The current snapshot is retained in memory, keyed by local user id.
pub async fn websocket(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if let Some(ticket) = social_ticket_from_protocols(&headers) {
        let account_id = {
            let mut tickets = state.social_realtime_tickets.lock().await;
            let now = std::time::Instant::now();
            tickets.retain(|_, (_, expires_at)| *expires_at > now);
            tickets
                .remove(&ticket)
                .filter(|(_, expires_at)| *expires_at > now)
                .map(|(account_id, _)| account_id)
        };
        let Some(account_id) = account_id else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        return upgrade
            .protocols(["efbx-social-v1"])
            .on_upgrade(move |socket| receive_social_realtime(socket, state, account_id));
    }

    let version = headers
        .get("x-efbx-presence-version")
        .and_then(|value| value.to_str().ok());
    if version != Some("1") {
        return (StatusCode::BAD_REQUEST, "unsupported presence version").into_response();
    }
    let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| !value.is_empty())
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };

    let account_id = {
        let connection = state.db.lock().await;
        match db::find_account_by_access_token(&connection, token) {
            Ok(Some(account)) => account.id,
            Ok(None) => return StatusCode::UNAUTHORIZED.into_response(),
            Err(error) => {
                tracing::error!(%error, "could not validate presence access token");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
    };

    upgrade.on_upgrade(move |socket| receive_presence(socket, state, account_id))
}

fn social_ticket_from_protocols(headers: &HeaderMap) -> Option<String> {
    let protocols = headers.get("sec-websocket-protocol")?.to_str().ok()?;
    let mut protocols = protocols.split(',').map(str::trim);
    let has_social_protocol = protocols
        .by_ref()
        .any(|protocol| protocol.eq_ignore_ascii_case("efbx-social-v1"));
    if !has_social_protocol {
        return None;
    }
    protocols
        .find(|protocol| !protocol.is_empty())
        .map(str::to_owned)
}

async fn receive_social_realtime(mut socket: WebSocket, _state: State, _account_id: i64) {
    // The local social API currently has no mutations to publish. Keep the
    // authenticated socket available for local event delivery and answer
    // control pings while the frontend performs its initial REST reconcile.
    loop {
        match socket.recv().await {
            Some(Ok(Message::Ping(payload))) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    break;
                }
            }
            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
            Some(Ok(_)) => {}
        }
    }
}

async fn receive_presence(mut socket: WebSocket, state: State, account_id: i64) {
    loop {
        match socket.recv().await {
            Some(Ok(Message::Text(text))) => {
                let Ok(snapshot) = serde_json::from_str::<serde_json::Value>(&text) else {
                    continue;
                };
                if snapshot.get("type").and_then(serde_json::Value::as_str)
                    == Some("presence_update")
                {
                    state.presence.write().await.insert(account_id, snapshot);
                }
            }
            Some(Ok(Message::Ping(payload))) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    break;
                }
            }
            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
            Some(Ok(_)) => {}
        }
    }
    state.presence.write().await.remove(&account_id);
}
