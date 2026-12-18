//! The root of the services of efbX.
//!
//! Two services of efbX answer on the root of their address:
//!
//! - `account.efbx.io` – the portal of the account, which the client app
//!   opens to sign the pilot in and which the application of the mobile
//!   phone reads;
//! - `windy.efbx.io` – the map of the wind, which the frontend opens in a
//!   frame with the ticket of the service.
//!
//! The backend serves the two from the same root and tells them apart by the
//! query of the request: the portal names the action `mobile-scan` and the
//! map of the wind names the ticket.

use axum::{
    body::Body,
    extract::{RawQuery, Request, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, query_value, AppState};

/// The action of the portal of the account that the application of the mobile
/// phone asks for.
const QR_ACTION: &str = "connector-mobile-qr";

/// Handles `GET /`.
///
/// The request is either the portal of the account or the map of the wind.
/// The map of the wind names the ticket in the query and the portal names the
/// action of the scan.
pub(crate) async fn page(
    State(state): State<Arc<AppState>>,
    _headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    if query_value(query.as_deref(), "ticket").is_some() {
        return windy_page();
    }
    account_page(
        query_value(query.as_deref(), "action").unwrap_or_default(),
        &state.connector_origin,
    )
}

/// Handles `POST /`.
///
/// The application of the mobile phone asks the portal of the account for the
/// signed address that the phone reads. The answer carries the address in
/// the field `url`.
pub(crate) async fn mobile_qr(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
    request: Request,
) -> Response {
    let action = query_value(query.as_deref(), "action").unwrap_or_default();
    if !action.eq_ignore_ascii_case(QR_ACTION) {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "success": false, "error": "unknown_account_action" }),
        );
    }

    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(token) = super::bearer_token(&headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "not_signed_in" }),
        );
    };
    if state.store().account(&token).is_none() {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "not_signed_in" }),
        );
    }

    let platform = body
        .get("platform")
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if platform != "ios" && platform != "android" {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_platform" }),
        );
    }

    // The original signs the address with a token that the application of the
    // mobile phone sends to the portal. The backend signs it with a token of
    // its own.
    let signed = super::auth::random_token();
    let base = state.public_base(&headers);
    let url = format!("{base}/?action=mobile-scan&t={signed}");

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "platform": platform,
            "url": url,
            "expiresIn": 900,
        }),
    )
}

/// The page of the portal of the account.
///
/// The page signs the pilot in against the local backend. It reads the
/// identity of the installation from the connector that runs on the machine
/// of the pilot, because the backend binds the account to it, and it shows
/// the access code that the client app needs.
fn account_page(action: String, connector_origin: &str) -> Response {
    let connector = escape_html(connector_origin.trim().trim_end_matches('/'));
    let action = escape_html(&action);
    let html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>efbX account</title>\n</head>\n<body>\n\
         <main id=\"efbx-account\" data-action=\"{action}\" data-connector=\"{connector}\">\n\
         <h1>efbX account</h1>\n\
         <p>The account portal of the local efbx.io backend.</p>\n\
         <form id=\"efbx-sign-in\">\n\
         <label>Name <input id=\"efbx-username\" name=\"username\" required></label>\n\
         <label>Email <input id=\"efbx-email\" name=\"email\" type=\"email\" required></label>\n\
         <button type=\"submit\">Create the account</button>\n\
         </form>\n\
         <pre id=\"efbx-result\" hidden></pre>\n\
         </main>\n\
         <script>\n\
         const main = document.getElementById('efbx-account');\n\
         const form = document.getElementById('efbx-sign-in');\n\
         const result = document.getElementById('efbx-result');\n\
         async function identity() {{\n\
         try {{\n\
         const answer = await fetch(main.dataset.connector + '/efbx/admin/macent');\n\
         if (!answer.ok) return '';\n\
         const document = await answer.json();\n\
         return document.macEnt || '';\n\
         }} catch (error) {{\n\
         return '';\n\
         }}\n\
         }}\n\
         form.addEventListener('submit', async (event) => {{\n\
         event.preventDefault();\n\
         result.hidden = false;\n\
         result.textContent = 'Creating the account...';\n\
         const answer = await fetch('/account/register', {{\n\
         method: 'POST',\n\
         headers: {{ 'Content-Type': 'application/json' }},\n\
         body: JSON.stringify({{\n\
         username: document.getElementById('efbx-username').value,\n\
         email: document.getElementById('efbx-email').value,\n\
         deviceIdentity: await identity(),\n\
         }})\n\
         }});\n\
         const account = await answer.json();\n\
         if (!answer.ok || !account.accessCode) {{\n\
         result.textContent = 'The account could not be created: ' + (account.error || answer.status);\n\
         return;\n\
         }}\n\
         result.textContent = 'Paste this access code into the client app:\\n\\n' + account.accessCode;\n\
         }});\n\
         </script>\n</body>\n</html>\n"
    );
    html_response(html)
}

/// Escapes the characters of a value that may be written into a document of
/// HTML.
fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("\u{26}amp;"),
            '<' => escaped.push_str("\u{3c}lt;"),
            '>' => escaped.push_str("\u{3e}gt;"),
            '"' => escaped.push_str("\u{22}quot;"),
            '\'' => escaped.push_str("\u{27}#39;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// The page of the map of the wind.
fn windy_page() -> Response {
    let html = "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>efbX wind map</title>\n</head>\n<body>\n\
         <main id=\"efbx-windy\"><h1>efbX wind map</h1></main>\n</body>\n</html>\n"
        .to_owned();
    html_response(html)
}

/// A document of HTML.
fn html_response(html: String) -> Response {
    let mut response = Response::new(Body::from(html));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response
}
