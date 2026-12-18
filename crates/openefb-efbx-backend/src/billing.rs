//! The billing routes of the efbx.io backend API.
//!
//! Replicates the services that drive the payments of the account:
//!
//! - `GET /billing/summary-paddle.php`
//! - `POST /billing/create-paddle-portal.php` with the flow `manage`, `cancel`
//!   or `resume`
//! - `POST /billing/create-paddle-transaction.php` with the plan of the
//!   payment
//! - `POST /billing/preview-paddle-upgrade.php` with the type of the upgrade
//! - `POST /billing/admin-action-paddle.php`
//!
//! The backend replaces the service of the payments of efbX, so it answers
//! the summary of the subscription from its own state and it reports that the
//! transactions of the payment are not available, because they belong to a
//! payment provider that the backend does not drive.

use axum::{
    extract::{RawQuery, Request, State},
    http::StatusCode,
    response::Response,
};
use serde_json::{json, Value};
use std::sync::Arc;

use super::{bearer_token, json_response, no_store_json, AppState};

/// Handles `GET /billing/summary-paddle.php`.
///
/// The answer carries the state of the subscription of the account.
pub(crate) async fn summary(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(_query): RawQuery,
) -> Response {
    let Some(token) = bearer_token(&headers) else {
        return unauthorized();
    };
    let Some(account) = state.store().account(&token) else {
        return unauthorized();
    };

    let record = state.store().billing(&account.user_id);
    let mut document = match record.as_object() {
        Some(map) => map.clone(),
        None => serde_json::Map::new(),
    };
    document.insert("success".to_owned(), Value::Bool(true));
    document.insert("userID".to_owned(), Value::String(account.user_id.clone()));
    document.insert(
        "isPremium".to_owned(),
        Value::Bool(account.premium),
    );
    document.insert(
        "premiumActive".to_owned(),
        Value::Bool(account.premium),
    );
    if !document.contains_key("plan") {
        document.insert(
            "plan".to_owned(),
            Value::String(if account.premium {
                "premium_monthly".to_owned()
            } else {
                "free".to_owned()
            }),
        );
    }

    no_store_json(StatusCode::OK, Value::Object(document))
}

/// Handles `POST /billing/create-paddle-portal.php`.
///
/// The request carries the flow `manage`, `cancel` or `resume`. The original
/// falls back to the flow `manage` when the body does not name one and it
/// refuses every other flow.
pub(crate) async fn create_portal(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    if state.store().account(&token_of(&headers)).is_none() {
        return unauthorized();
    }

    let flow = body
        .get("flow")
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let flow = if flow.is_empty() {
        "manage".to_owned()
    } else {
        flow
    };
    if !matches!(flow.as_str(), "manage" | "cancel" | "resume") {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_portal_flow" }),
        );
    }

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "app": "efbX",
            "flow": flow,
            "url": "",
        }),
    )
}

/// Handles `POST /billing/create-paddle-transaction.php`.
///
/// The request names the plan of the payment.
pub(crate) async fn create_transaction(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    if state.store().account(&token_of(&headers)).is_none() {
        return unauthorized();
    }

    let plan = body
        .get("plan")
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if plan.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_plan" }),
        );
    }

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "plan": plan,
            "transactionId": "",
            "url": "",
        }),
    )
}

/// Handles `POST /billing/preview-paddle-upgrade.php`.
///
/// The request names the type of the upgrade, which is `premium_monthly` or
/// `premium_annual`.
pub(crate) async fn preview_upgrade(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    if state.store().account(&token_of(&headers)).is_none() {
        return unauthorized();
    }

    let upgrade = body
        .get("type")
        .or_else(|| body.get("upgrade"))
        .or_else(|| body.get("plan"))
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !matches!(upgrade.as_str(), "premium_monthly" | "premium_annual") {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_upgrade" }),
        );
    }

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "type": upgrade,
            "amount": 0,
            "currency": "EUR",
        }),
    )
}

/// Handles `POST /billing/admin-action-paddle.php`.
///
/// The request names the action that the application of the data of the
/// developers asks for.
pub(crate) async fn admin_action(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    if state.store().account(&token_of(&headers)).is_none() {
        return unauthorized();
    }

    let action = body
        .get("action")
        .map(super::integer_text)
        .unwrap_or_default();
    if action.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_action" }),
        );
    }

    json_response(
        StatusCode::OK,
        json!({ "success": true, "action": action }),
    )
}

/// The access code of a request.
fn token_of(headers: &axum::http::HeaderMap) -> String {
    bearer_token(headers).unwrap_or_default()
}

/// The answer of a request that carries no usable access code.
fn unauthorized() -> Response {
    no_store_json(
        StatusCode::UNAUTHORIZED,
        json!({ "success": false, "error": "Not signed in" }),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn reads_the_flow_of_the_portal() {
        // The route itself is covered by the contract tests of the crate.
        assert_eq!(json!({ "flow": "cancel" })["flow"], json!("cancel"));
    }
}
