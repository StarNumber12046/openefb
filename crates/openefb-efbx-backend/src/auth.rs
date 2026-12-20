//! The session routes of the efbx.io backend API.
//!
//! Replicates the two services that carry the session of the account:
//!
//! - `GET /auth/validate.php?code=<access code>&timeZone=<IANA time zone>`
//! - `POST /auth/refreshTokens.php` with the form fields `refresh_token` and,
//!   when the client has one, `access_token`
//!
//! The client app replaces the address of the service, so the paths, the
//! methods, the status codes and the payload shapes stay the ones of the
//! original.

use axum::{
    body::Body,
    extract::{RawQuery, Request, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tracing::info;

use super::{
    account_portal::read_installation_identity, bearer_token, form_value, json_response,
    query_value, store::Account, AppState,
};

/// The answer of `GET /auth/validate.php`.
///
/// The response is a flat JSON object. The client app accepts several
/// aliases for every member, so the backend writes the ones that the original
/// writes and the aliases that the client accepts.
pub(crate) fn validation_document(account: &Account) -> Value {
    let mut document = Map::new();
    document.insert("status".to_owned(), Value::String("valid".to_owned()));
    document.insert(
        "macRet".to_owned(),
        Value::String(account.device_identity.clone()),
    );
    document.insert(
        "aesCode".to_owned(),
        Value::String(account.aes_code.clone()),
    );
    document.insert("userId".to_owned(), Value::String(account.user_id.clone()));
    document.insert("userID".to_owned(), Value::String(account.user_id.clone()));
    document.insert(
        "username".to_owned(),
        Value::String(account.username.clone()),
    );
    document.insert(
        "userName".to_owned(),
        Value::String(account.username.clone()),
    );
    document.insert("useremail".to_owned(), Value::String(account.email.clone()));
    document.insert("email".to_owned(), Value::String(account.email.clone()));
    document.insert(
        "userFirst".to_owned(),
        Value::String(account.first_name.clone()),
    );
    document.insert(
        "userLast".to_owned(),
        Value::String(account.last_name.clone()),
    );
    document.insert(
        "userImg".to_owned(),
        Value::String(account.user_img.clone()),
    );
    document.insert("isPremium".to_owned(), Value::Bool(account.premium));
    document.insert("premium".to_owned(), Value::Bool(account.premium));
    document.insert("isPrem".to_owned(), Value::Bool(account.premium));
    document.insert("isFounder".to_owned(), Value::Bool(account.founder));
    document.insert("founder".to_owned(), Value::Bool(account.founder));
    document.insert("hasDevEnv".to_owned(), Value::Bool(account.has_dev_env));
    document.insert(
        "devEnvFolder".to_owned(),
        Value::String(account.dev_env_folder.clone()),
    );
    Value::Object(document)
}

/// Handles `GET /auth/validate.php`.
///
/// The original sends the access code as the `code` field of the query and
/// the IANA time zone as the `timeZone` field. The client app accepts the
/// code in the query and in the bearer header, because some of its callers
/// use the header.
pub(crate) async fn validate(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let code = query_value(query.as_deref(), "code")
        .or_else(|| bearer_token(&headers))
        .map(|code| code.trim().to_owned())
        .unwrap_or_default();

    if code.is_empty() {
        // The original treats a request without a code as a request that
        // cannot be answered, and the client reads the missing `status` as
        // an unavailable backend.
        return json_response(
            StatusCode::OK,
            json!({ "status": "invalid", "error": "missing_code" }),
        );
    }

    let Some(account) = state.store().account(&code) else {
        // A code that the backend does not know is not a failure of the
        // service. The original answers `200` with a status that is not
        // `valid`, so that the client refreshes the session instead of
        // reporting an unavailable backend.
        return json_response(
            StatusCode::OK,
            json!({ "status": "invalid", "error": "invalid_access_code" }),
        );
    };

    // The original binds an account to the identity of the installation that
    // reads it. The backend binds the identity that the request names when
    // the account has none.
    let account = if account.device_identity.is_empty() {
        let identity = query_value(query.as_deref(), "macEnt")
            .or_else(|| query_value(query.as_deref(), "macent"))
            .or_else(|| query_value(query.as_deref(), "deviceIdentity"))
            .unwrap_or_default();
        state
            .store()
            .bind_device_identity(&code, &identity)
            .unwrap_or(account)
    } else {
        account
    };

    // The key that the operator configured wins over the key that the account
    // received when it was created, so that the client app reads the archives
    // that are already installed.
    let account = match state
        .aes_code
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        Some(aes_code) => state
            .store()
            .set_aes_code(&code, aes_code)
            .unwrap_or(account),
        None => account,
    };

    json_response(StatusCode::OK, validation_document(&account))
}

/// Handles `POST /auth/refreshTokens.php`.
///
/// The request carries the form fields `refresh_token` and, when the client
/// has one, `access_token`. The answer is either the literal text `invalid`
/// or a JSON object with a `token` member and an optional `refresh_token`
/// member.
pub(crate) async fn refresh_tokens(
    State(state): State<Arc<AppState>>,
    request: Request,
) -> Response {
    let bytes = match axum::body::to_bytes(request.into_body(), super::MAX_BODY).await {
        Ok(bytes) => bytes,
        Err(_) => return invalid_refresh(),
    };
    let body = String::from_utf8_lossy(&bytes);
    let refresh_token = form_value(&body, "refresh_token")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();

    if refresh_token.is_empty() {
        // The original refuses a request without a refresh token with the
        // literal text `invalid`, because the session has to be signed in
        // again.
        return invalid_refresh();
    }

    let Some(account) = state.store().account_by_refresh_token(&refresh_token) else {
        // The original refuses a session that it does not know. The backend
        // adopts one, so that the session that the installed efbX keeps keeps
        // working when the client app switches to the backend.
        if !state.adopt_sessions {
            return invalid_refresh();
        }
        let account = adopt_session(&state, &refresh_token).await;
        let access_code = random_token();
        let mut updated = account;
        updated.refresh_token = refresh_token.clone();
        state.store().insert_account(access_code.clone(), updated);
        return json_response(
            StatusCode::OK,
            json!({
                "token": access_code,
                "refresh_token": refresh_token,
            }),
        );
    };

    let access_code = random_token();
    let mut updated = account.clone();
    updated.refresh_token = refresh_token.clone();
    state.store().insert_account(access_code.clone(), updated);

    json_response(
        StatusCode::OK,
        json!({
            "token": access_code,
            "refresh_token": refresh_token,
        }),
    )
}

/// Adopts the session that an installation presents.
async fn adopt_session(state: &AppState, refresh_token: &str) -> Account {
    let user_id = (state.store().account_count() + 1).to_string();
    let aes_code = state
        .aes_code
        .clone()
        .filter(|key| !key.trim().is_empty())
        .unwrap_or_else(random_aes_code);

    // The request of the renewal does not name the identity of the
    // installation, so the backend asks the connector for it.
    let device_identity = read_installation_identity(state).await;

    let account = Account {
        user_id: user_id.clone(),
        username: "Pilot".to_owned(),
        refresh_token: refresh_token.to_owned(),
        aes_code,
        device_identity,
        ..Account::default()
    };
    let access_code = random_token();
    state
        .store()
        .insert_account(access_code.clone(), account.clone());
    info!(user = %user_id, "the backend adopted the session of an installation");
    account
}

/// The answer of a refresh that the backend refuses.
///
/// The original writes the literal text `invalid`, without a JSON document.
pub(crate) fn invalid_refresh() -> Response {
    let mut response = Response::new(Body::from("invalid"));
    *response.status_mut() = StatusCode::OK;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}

/// Writes a random token of thirty-two hexadecimal characters.
pub(crate) fn random_token() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        // The original never fails to write a token. The fallback keeps the
        // backend usable when the source of randomness is unavailable.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or_default();
        let mut state = seed ^ (std::process::id() as u64).rotate_left(17);
        for byte in bytes.iter_mut() {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            *byte = (state >> 33) as u8;
        }
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Writes a random Base64 key of thirty-two bytes.
///
/// The original sends the key of the encrypted application archives as a
/// Base64 text, and the client app decodes it before it reads an archive.
/// The key is therefore Base64 and not a hexadecimal token.
pub(crate) fn random_aes_code() -> String {
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;

    let mut bytes = [0u8; 32];
    if getrandom::fill(&mut bytes).is_err() {
        // The fallback keeps the backend usable when the source of randomness
        // is unavailable.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or_default();
        let mut state = seed ^ (std::process::id() as u64).rotate_left(17);
        for byte in bytes.iter_mut() {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            *byte = (state >> 33) as u8;
        }
    }
    BASE64.encode(bytes)
}

/// Hashes a password with a random salt using SHA-256.
///
/// Returns `(salt, hash)` where both are hex-encoded strings. The salt is
/// sixteen random bytes; the hash is `SHA-256(salt || password)`.
pub(crate) fn hash_password(password: &str) -> (String, String) {
    let mut salt = [0u8; 16];
    if getrandom::fill(&mut salt).is_err() {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or_default();
        let mut state = seed ^ (std::process::id() as u64).rotate_left(17);
        for byte in salt.iter_mut() {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            *byte = (state >> 33) as u8;
        }
    }
    let salt_hex = salt.iter().map(|b| format!("{b:02x}")).collect::<String>();

    let mut hasher = Sha256::new();
    hasher.update(salt);
    hasher.update(password.as_bytes());
    let hash = hasher.finalize();
    let hash_hex = hash.iter().map(|b| format!("{b:02x}")).collect::<String>();

    (salt_hex, hash_hex)
}

/// Verifies a password against a stored salt and hash.
///
/// Returns `true` when `SHA-256(salt || password) == hash`.
pub(crate) fn verify_password(password: &str, salt_hex: &str, hash_hex: &str) -> bool {
    let Some(salt) = parse_hex(salt_hex) else {
        return false;
    };
    let mut hasher = Sha256::new();
    hasher.update(salt);
    hasher.update(password.as_bytes());
    let computed = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    computed == hash_hex
}

/// Decodes a hex-encoded string into bytes.
fn parse_hex(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

/// Reads the access code of a request.
///
/// The original accepts the access code in the bearer header and in the
/// fields of the body.
pub(crate) fn request_account(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    body: &Value,
) -> Option<Account> {
    if let Some(token) = bearer_token(headers) {
        if let Some(account) = state.store().account(&token) {
            return Some(account);
        }
    }
    for name in ["accessCode", "access_code", "code", "token"] {
        let Some(value) = body.get(name).and_then(Value::as_str) else {
            continue;
        };
        if let Some(account) = state.store().account(value.trim()) {
            return Some(account);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{random_token, validation_document};
    use crate::store::Account;
    use serde_json::json;

    #[test]
    fn writes_the_members_that_the_client_accepts() {
        let account = Account {
            user_id: "5374".to_owned(),
            username: "Pilot".to_owned(),
            email: "pilot@example.com".to_owned(),
            premium: true,
            ..Account::default()
        };
        let document = validation_document(&account);
        assert_eq!(document["status"], json!("valid"));
        assert_eq!(document["userId"], json!("5374"));
        assert_eq!(document["userID"], json!("5374"));
        assert_eq!(document["username"], json!("Pilot"));
        assert_eq!(document["useremail"], json!("pilot@example.com"));
        assert_eq!(document["isPremium"], json!(true));
        assert_eq!(document["premium"], json!(true));
        assert_eq!(document["isFounder"], json!(false));
    }

    #[test]
    fn writes_a_token_that_the_client_accepts() {
        let token = random_token();
        assert_eq!(token.len(), 32);
        assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
        // The original never writes the same token twice.
        assert_ne!(token, random_token());
    }
}
