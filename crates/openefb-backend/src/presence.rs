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
