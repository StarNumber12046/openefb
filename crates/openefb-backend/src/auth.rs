//! Account session handlers and local account management.
//!
//! These implement the efbX auth surface (`auth/validate.php`,
//! `auth/refreshTokens.php`) against local accounts, plus backend-owned
//! sign-in, sign-up and token endpoints.

use crate::State;
use axum::extract::{Query, State as AxumState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

/// Query parameters of `auth/validate.php`.
#[derive(serde::Deserialize)]
pub struct ValidateQuery {
    pub code: String,
    #[serde(default, alias = "timeZone")]
    pub time_zone: String,
}

/// Body of `auth/refreshTokens.php`.
#[derive(serde::Deserialize)]
pub struct RefreshBody {
    pub refresh_token: String,
    #[serde(default)]
    pub access_token: String,
}

/// Response of `auth/validate.php` — a flat JSON map, mirroring efbX.
#[derive(Serialize)]
pub struct ValidateResponse {
    status: String,
    #[serde(rename = "macRet", skip_serializing_if = "Option::is_none")]
    mac_ret: Option<String>,
    #[serde(rename = "userID", skip_serializing_if = "Option::is_none")]
    user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    useremail: Option<String>,
    #[serde(rename = "aesCode", skip_serializing_if = "Option::is_none")]
    aes_code: Option<String>,
    #[serde(rename = "userFirst", skip_serializing_if = "Option::is_none")]
    user_first: Option<String>,
    #[serde(rename = "userLast", skip_serializing_if = "Option::is_none")]
    user_last: Option<String>,
    #[serde(rename = "userImg", skip_serializing_if = "Option::is_none")]
    user_img: Option<String>,
    #[serde(rename = "isPremium", skip_serializing_if = "Option::is_none")]
    is_premium: Option<bool>,
    #[serde(rename = "isFounder", skip_serializing_if = "Option::is_none")]
    is_founder: Option<bool>,
    #[serde(rename = "hasDevEnv", skip_serializing_if = "Option::is_none")]
    has_dev_env: Option<bool>,
}

/// GET /auth/validate.php — validates an access token and returns the session.
pub async fn validate(
    AxumState(state): AxumState<State>,
    Query(query): Query<ValidateQuery>,
) -> Result<impl IntoResponse, Response> {
    let db = state.db.lock().await;
    let account =
        crate::db::find_account_by_access_token(&db, &query.code).map_err(internal_error)?;
    let Some(account) = account else {
        return Ok((StatusCode::UNAUTHORIZED, "invalid").into_response());
    };

    let response = ValidateResponse {
        status: "valid".to_owned(),
        mac_ret: account.device_identity,
        user_id: Some(account.id.to_string()),
        username: Some(account.username),
        useremail: Some(account.email),
        aes_code: None, // plaintext archives are served by this backend
        user_first: None,
        user_last: None,
        user_img: None,
        // This backend grants the maximum efbX entitlement to every valid
        // account. Keep the stored billing flag for account administration,
        // but report the entitlement the connector uses to gate features.
        is_premium: Some(true),
        is_founder: Some(account.is_founder),
        has_dev_env: Some(account.is_developer),
    };

    Ok((
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        serde_json::to_string(&response).unwrap(),
    )
        .into_response())
}

/// POST /auth/refreshTokens.php — renews an access token from a refresh token.
pub async fn refresh_tokens(
    AxumState(state): AxumState<State>,
    axum::extract::Form(body): axum::extract::Form<RefreshBody>,
) -> Result<impl IntoResponse, Response> {
    let db = state.db.lock().await;
    let account = crate::db::find_account_by_refresh_token(&db, &body.refresh_token)
        .map_err(internal_error)?;
    let Some(account) = account else {
        return Ok("invalid".into_response());
    };

    let tokens = issue_tokens(&db, account.id).map_err(internal_error)?;

    let mut map = serde_json::Map::new();
    map.insert("token".to_owned(), Value::String(tokens.access_token));
    if let Some(refresh) = &tokens.refresh_token {
        map.insert("refresh_token".to_owned(), Value::String(refresh.clone()));
    }

    Ok(serde_json::to_string(&map).unwrap().into_response())
}

/// POST /signup — creates a local account.
pub async fn signup(
    AxumState(state): AxumState<State>,
    Json(payload): Json<serde_json::Value>,
) -> Result<impl IntoResponse, Response> {
    let username = payload
        .get("username")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "missing username").into_response())?;
    let email = payload
        .get("email")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "missing email").into_response())?;
    let password = payload
        .get("password")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "missing password").into_response())?;

    let db = state.db.lock().await;
    let account = match crate::db::create_account(&db, username, email, password) {
        Ok(account) => account,
        Err(rusqlite::Error::SqliteFailure(err, _))
            if err.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            return Ok((
                StatusCode::CONFLICT,
                Json(serde_json::json!({ "error": "Username or email already exists." })),
            )
                .into_response());
        }
        Err(error) => return Err(internal_error(error)),
    };
    let tokens = issue_tokens(&db, account.id).map_err(internal_error)?;

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "userId": account.id,
            "username": account.username,
            "email": account.email,
            "access_token": tokens.access_token,
            "refresh_token": tokens.refresh_token,
        })),
    )
        .into_response())
}

/// POST /signin — authenticates a local account and returns tokens.
pub async fn signin(
    AxumState(state): AxumState<State>,
    Json(payload): Json<serde_json::Value>,
) -> Result<impl IntoResponse, Response> {
    let username = payload
        .get("username")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "missing username").into_response())?;
    let password = payload
        .get("password")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "missing password").into_response())?;

    let db = state.db.lock().await;
    let account = crate::db::verify_account(&db, username, password).map_err(internal_error)?;
    let Some(account) = account else {
        return Ok((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Invalid username or password." })),
        )
            .into_response());
    };

    let tokens = issue_tokens(&db, account.id).map_err(internal_error)?;

    Ok(Json(serde_json::json!({
        "userId": account.id,
        "access_token": tokens.access_token,
        "refresh_token": tokens.refresh_token,
    }))
    .into_response())
}

/// POST /token — exchanges a refresh token for a fresh access token.
pub async fn token(
    AxumState(state): AxumState<State>,
    axum::extract::Form(body): axum::extract::Form<RefreshBody>,
) -> Result<impl IntoResponse, Response> {
    refresh_tokens(AxumState(state), axum::extract::Form(body)).await
}

/// Tokens issued for an account.
struct IssuedTokens {
    access_token: String,
    refresh_token: Option<String>,
}

/// Issues a new access/refresh token pair for an account.
fn issue_tokens(
    db: &rusqlite::Connection,
    account_id: i64,
) -> Result<IssuedTokens, rusqlite::Error> {
    let access_token = random_token(32);
    let refresh_token = random_token(48);
    let expires_at = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 7 * 24 * 60 * 60)
        .to_string();

    db.execute(
        "INSERT INTO tokens (account_id, access_token, refresh_token, expires_at)
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![account_id, access_token, refresh_token, expires_at],
    )?;

    Ok(IssuedTokens {
        access_token,
        refresh_token: Some(refresh_token),
    })
}

/// Generates a random hex token of the given byte length.
fn random_token(len: usize) -> String {
    use sha2::{Digest, Sha256};
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let mut hasher = Sha256::new();
    hasher.update(now.to_le_bytes());
    hasher.update(n.to_le_bytes());
    let bytes = hasher.finalize();
    let mut out = String::with_capacity(len * 2);
    for byte in &bytes[..len.min(bytes.len())] {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn internal_error<E: std::fmt::Display>(error: E) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
}
