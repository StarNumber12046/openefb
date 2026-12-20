//! The portal of the account.
//!
//! Replicates the portal of efbX, which the client app opens to sign the
//! pilot in:
//!
//! - `GET /account/`
//! - `POST /account/register`
//!
//! The backend replaces the portal, so it issues the access code and the
//! refresh token of the account itself. The client app receives them in the
//! same fields that the original uses.

use axum::{
    body::Body,
    extract::{RawQuery, Request, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, query_value, store::Account, AppState};

/// Handles `GET /account/`.
///
/// The answer is a document of HTML that carries the address of the portal.
/// The original reads the action of the query, for example the action
/// `mobile-scan`.
pub(crate) async fn portal(
    State(_state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
) -> Response {
    let action = query_value(query.as_deref(), "action").unwrap_or_default();
    let html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>efbX account</title>\n</head>\n<body>\n\
         <main id=\"efbx-account\" data-action=\"{action}\">\n\
         <h1>efbX account</h1>\n\
         <p>The account portal of the local efbx.io backend.</p>\n\
         </main>\n</body>\n</html>\n"
    );

    let mut response = Response::new(Body::from(html));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response
}

/// Handles `POST /account/register`.
///
/// The request carries the name and the email address of the pilot. The
/// answer carries the access code and the refresh token of the new account.
pub(crate) async fn register(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };

    let username = body
        .get("username")
        .or_else(|| body.get("userName"))
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let email = body
        .get("email")
        .or_else(|| body.get("useremail"))
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();

    // The password of the account, if the caller named one. A password lets
    // the pilot sign in later with `POST /account/login` instead of needing
    // an access code from the portal.
    let password = body
        .get("password")
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();

    if username.is_empty() || email.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_account" }),
        );
    }

    // The original binds the account to the identity of the installation that
    // reads it. The portal of the local backend reads the identity from the
    // connector and sends it with the registration, so that the client app
    // accepts the session that the backend answers.
    let device_identity = body
        .get("deviceIdentity")
        .or_else(|| body.get("device_identity"))
        .or_else(|| body.get("macEnt"))
        .or_else(|| body.get("macent"))
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();

    // The portal of the account asks the connector for the identity of the
    // installation, and the browser may refuse the request when the origin
    // of the page is not the origin that the connector allows. The backend
    // asks the connector itself in that case, so that the account is always
    // bound to the installation that reads it.
    let device_identity = if device_identity.is_empty() {
        read_installation_identity(&state).await
    } else {
        device_identity
    };

    let user_id = next_user_id(&state);
    let access_code = super::auth::random_token();
    let refresh_token = super::auth::random_token();

    // The original sends the key of the encrypted application archives in the
    // answer of the validation of the session. The client app needs the key
    // of the archives that are already installed, so the backend hands out
    // the key that the operator configured.
    let aes_code = state
        .aes_code
        .clone()
        .filter(|key| !key.trim().is_empty())
        .unwrap_or_else(super::auth::random_aes_code);

    // Hash the password with a random salt, if the caller named one.
    let (password_salt, password_hash) = if password.is_empty() {
        (String::new(), String::new())
    } else {
        super::auth::hash_password(&password)
    };

    let account = Account {
        user_id: user_id.clone(),
        username: username.clone(),
        email: email.clone(),
        refresh_token: refresh_token.clone(),
        aes_code,
        device_identity,
        password_salt,
        password_hash,
        ..Account::default()
    };
    state.store().insert_account(access_code.clone(), account);

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "userId": user_id,
            "userID": user_id,
            "username": username,
            "email": email,
            "accessCode": access_code,
            "access_token": access_code,
            "refreshToken": refresh_token,
            "refresh_token": refresh_token,
        }),
    )
}

/// Handles `POST /account/login`.
///
/// The request carries the email address and password of the pilot. The
/// answer carries the access code and refresh token of the account, the
/// same way that `POST /account/register` does.
pub(crate) async fn login(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };

    let email = body
        .get("email")
        .or_else(|| body.get("useremail"))
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let password = body
        .get("password")
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();

    if email.is_empty() || password.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_login" }),
        );
    }

    let Some(account) = state.store().account_by_email(&email) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_login" }),
        );
    };

    if !super::auth::verify_password(&password, &account.password_salt, &account.password_hash) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_login" }),
        );
    }

    let access_code = super::auth::random_token();
    let refresh_token = super::auth::random_token();

    // Update the refresh token of the account in place.
    let mut updated = account.clone();
    updated.refresh_token = refresh_token.clone();
    state.store().insert_account(access_code.clone(), updated);

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "userId": account.user_id,
            "userID": account.user_id,
            "username": account.username,
            "email": account.email,
            "accessCode": access_code,
            "access_token": access_code,
            "refreshToken": refresh_token,
            "refresh_token": refresh_token,
        }),
    )
}

/// The number of the next account of the backend.
fn next_user_id(state: &AppState) -> String {
    (state.store().account_count() + 1).to_string()
}

/// Reads the identity of the installation from the connector.
///
/// The connector answers the route `/efbx/admin/macent` with the identity of
/// the installation of the machine of the pilot. The answer is empty when the
/// connector cannot be reached or when it does not know the identity yet.
pub(crate) async fn read_installation_identity(state: &AppState) -> String {
    let origin = state.connector_origin.trim().trim_end_matches('/');
    if origin.is_empty() {
        return String::new();
    }

    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(1))
        .build()
    {
        Ok(client) => client,
        Err(_) => return String::new(),
    };
    let Ok(response) = client
        .get(format!("{origin}/efbx/admin/macent"))
        .send()
        .await
    else {
        return String::new();
    };
    if !response.status().is_success() {
        return String::new();
    }
    let Ok(document) = response.json::<serde_json::Value>().await else {
        return String::new();
    };
    document
        .get("macEnt")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned()
}
