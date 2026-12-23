//! Direct SimBrief login through Navigraph's OAuth device authorization flow.

use crate::State;
use axum::{
    body::to_bytes,
    extract::Request,
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};

const DEVICE_URL: &str = "https://identity.api.navigraph.com/connect/deviceauthorization";
const TOKEN_URL: &str = "https://identity.api.navigraph.com/connect/token";

pub(crate) async fn device_auth(state: &State, request: Request) -> Response {
    let fields = match form(request).await {
        Ok(fields) => fields,
        Err(response) => return response,
    };
    let action = fields.get("action").map(String::as_str).unwrap_or("");
    match action.to_ascii_lowercase().as_str() {
        "start" => start(state).await,
        "poll" => poll(state, &fields).await,
        _ => error(StatusCode::BAD_REQUEST, "invalid_action"),
    }
}

pub(crate) async fn refresh(state: &State, request: Request) -> Response {
    let fields = match form(request).await {
        Ok(fields) => fields,
        Err(response) => return response,
    };
    let Some(refresh_token) = fields.get("refreshToken").filter(|value| !value.is_empty()) else {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    };
    let Some((client_id, client_secret)) = credentials(state) else {
        return error(StatusCode::BAD_GATEWAY, "auth_unavailable");
    };
    let response = reqwest::Client::new()
        .post(TOKEN_URL)
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
            ("refresh_token", refresh_token.as_str()),
        ])
        .send()
        .await;
    upstream_json(response).await
}

async fn start(state: &State) -> Response {
    let Some((client_id, client_secret)) = credentials(state) else {
        return error(StatusCode::BAD_GATEWAY, "auth_unavailable");
    };
    let mut random = [0u8; 32];
    if getrandom::fill(&mut random).is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "auth_unavailable");
    }
    let verifier = URL_SAFE_NO_PAD.encode(random);
    let challenge = URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
    use sha2::Digest;
    let response = reqwest::Client::new()
        .post(DEVICE_URL)
        .form(&[
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ])
        .send()
        .await;
    let (status, value) = match upstream_value(response).await {
        Ok(result) => result,
        Err(response) => return response,
    };
    if !status.is_success() {
        return json_response(status, value);
    }
    let Some(code) = value.get("device_code").and_then(Value::as_str) else {
        return error(StatusCode::BAD_GATEWAY, "invalid_auth_response");
    };
    let device_code = code.to_owned();
    let mut session_bytes = [0u8; 16];
    if getrandom::fill(&mut session_bytes).is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "auth_unavailable");
    }
    let auth_session_id = URL_SAFE_NO_PAD.encode(session_bytes);
    state
        .navigraph_pending
        .lock()
        .await
        .insert(auth_session_id.clone(), (device_code, verifier));
    let mut value = value;
    let Some(object) = value.as_object_mut() else {
        return error(StatusCode::BAD_GATEWAY, "invalid_auth_response");
    };
    object.remove("device_code");
    object.insert("status".to_owned(), Value::String("ok".to_owned()));
    object.insert("auth_session_id".to_owned(), Value::String(auth_session_id));
    json_response(StatusCode::OK, value)
}

async fn poll(state: &State, fields: &std::collections::HashMap<String, String>) -> Response {
    let Some(auth_session_id) = fields
        .get("auth_session_id")
        .filter(|value| !value.is_empty())
    else {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    };
    let Some((device_code, verifier)) = state
        .navigraph_pending
        .lock()
        .await
        .get(auth_session_id)
        .cloned()
    else {
        return error(StatusCode::BAD_REQUEST, "invalid_auth_session");
    };
    let Some((client_id, client_secret)) = credentials(state) else {
        return error(StatusCode::BAD_GATEWAY, "auth_unavailable");
    };
    let response = reqwest::Client::new()
        .post(TOKEN_URL)
        .form(&[
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", device_code.as_str()),
            ("code_verifier", verifier.as_str()),
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
            ("scope", "openid simbrief offline_access"),
        ])
        .send()
        .await;
    let result = upstream_value(response).await;
    if let Ok((status, value)) = &result {
        if status.is_success()
            || value
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|e| e != "authorization_pending" && e != "slow_down")
        {
            state.navigraph_pending.lock().await.remove(auth_session_id);
        }
    }
    match result {
        Ok((status, mut value)) => {
            if status.is_success() {
                value.as_object_mut().map(|object| {
                    object.insert("status".to_owned(), Value::String("approved".to_owned()));
                });
            } else if value.get("error").and_then(Value::as_str) == Some("authorization_pending")
                || value.get("error").and_then(Value::as_str) == Some("slow_down")
            {
                value = json!({"status": "pending"});
            } else {
                let state_name = value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("failed");
                value = json!({"status": state_name});
            }
            json_response(StatusCode::OK, value)
        }
        Err(response) => response,
    }
}

fn credentials(state: &State) -> Option<(String, String)> {
    Some((
        state.config.navigraph_client_id.clone()?,
        state.config.navigraph_client_secret.clone()?,
    ))
}

async fn form(request: Request) -> Result<std::collections::HashMap<String, String>, Response> {
    let bytes = to_bytes(request.into_body(), 64 * 1024)
        .await
        .map_err(|_| error(StatusCode::BAD_REQUEST, "invalid_request"))?;
    let pairs = url::form_urlencoded::parse(&bytes)
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    Ok(pairs)
}

async fn upstream_json(result: Result<reqwest::Response, reqwest::Error>) -> Response {
    match upstream_value(result).await {
        Ok((status, value)) => json_response(status, value),
        Err(response) => response,
    }
}

async fn upstream_value(
    result: Result<reqwest::Response, reqwest::Error>,
) -> Result<(StatusCode, Value), Response> {
    let response = result.map_err(|upstream_error| {
        error(
            if upstream_error.is_timeout() {
                StatusCode::GATEWAY_TIMEOUT
            } else {
                StatusCode::BAD_GATEWAY
            },
            if upstream_error.is_timeout() {
                "auth_timeout"
            } else {
                "auth_unavailable"
            },
        )
    })?;
    let status =
        StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let value = response
        .json()
        .await
        .map_err(|_| error(StatusCode::BAD_GATEWAY, "invalid_auth_response"))?;
    Ok((status, value))
}

fn json_response(status: StatusCode, value: Value) -> Response {
    let mut response = Response::new(value.to_string().into());
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

fn error(status: StatusCode, message: &str) -> Response {
    json_response(status, json!({"error": message}))
}
