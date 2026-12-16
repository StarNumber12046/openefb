//! The routes of the billing account of efbX.
//!
//! The original connector relays the routes of the billing to the backend of
//! efbX, which drives the payments of Paddle. It sends the access code of the
//! account in the header of the request and it forwards the state and the body
//! of the answer of the backend.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`:
//!
//! - `WebServer.cs:28090` — `BillingRevision`, the revision of the billing.
//! - `WebServer.cs:29842` — `BillingPaymentMethodPortal`, the portal of the
//!   payment method.
//! - `WebServer.cs:29900` — `BillingRefreshApps`, the refresh of the
//!   applications after a change of the rights of the account.
//! - `WebServer.cs:29930` — `BillingCheckout`, the transaction of the
//!   payment.
//! - `WebServer.cs:29992` — `BillingUpgradePreview`, the preview of the
//!   upgrade of the account.
//! - `WebServer.cs:12316` — `RefreshAppsAfterBillingEntitlementChangeAsync`.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// The maximum size of the body of a request of the billing.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// Answers `GET /efbx/billing/revision`.
///
/// The original asks the backend for the revision of the billing of the
/// account, so that the frontend knows whether it has to show the payment.
pub(crate) async fn revision(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/billing/revision");
    }

    let Some(code) = state.root_access_code() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "Not signed in" }),
        );
    };

    let url = format!(
        "{}revision-paddle.php",
        state.billing_api_origin().unwrap_or_default()
    );
    if url.trim_start_matches('/').is_empty() {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "success": false, "error": "billing_revision_unavailable" }),
        );
    }

    let response = state
        .cloud
        .client()
        .get(&url)
        .bearer_auth(code)
        .send()
        .await;
    let Ok(response) = response else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "success": false, "error": "billing_revision_unavailable" }),
        );
    };

    let status = response.status();
    let body = response.bytes().await.unwrap_or_default();
    no_store(raw_json_response(status, body.to_vec()))
}

/// Answers `POST /efbx/billing/payment-method-portal`.
///
/// The original asks the backend for the portal of Paddle, so that the pilot
/// may manage, cancel or resume the subscription of the account.
pub(crate) async fn payment_method_portal(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/billing/payment-method-portal");
    }

    let Some(code) = state.root_access_code() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "Not signed in" }),
        );
    };

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(_) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "success": false, "error": "invalid_json" }),
            )
        }
    };
    let flow = match flow_of(&body) {
        Some(flow) => flow,
        None => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "success": false, "error": "invalid_json" }),
            )
        }
    };
    if !matches!(flow.as_str(), "manage" | "cancel" | "resume") {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_portal_flow" }),
        );
    }

    let Some(origin) = state.billing_api_origin() else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "success": false, "error": "billing_api_unavailable" }),
        );
    };
    let url = format!("{origin}create-paddle-portal.php");
    let response = state
        .cloud
        .client()
        .post(&url)
        .bearer_auth(code)
        .json(&json!({ "app": "efbX", "flow": flow }))
        .send()
        .await;
    match response {
        Ok(response) => forward(response).await,
        Err(error) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "success": false, "error": error.to_string() }),
        ),
    }
}

/// Answers `POST /efbx/billing/checkout`.
///
/// The original asks the backend for the transaction of the payment of the
/// plan that the body names.
pub(crate) async fn checkout(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/billing/checkout");
    }

    let Some(code) = state.root_access_code() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "Not signed in" }),
        );
    };

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "success": false, "error": "invalid_json" }),
            )
        }
    };
    let plan = match plan_of(&body) {
        Ok(plan) => plan,
        Err(PlanError::InvalidJson) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "success": false, "error": "invalid_json" }),
            )
        }
        Err(PlanError::Missing) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "success": false, "error": "invalid_plan" }),
            )
        }
    };

    let Some(origin) = state.billing_api_origin() else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "success": false, "error": "billing_api_unavailable" }),
        );
    };
    let url = format!("{origin}create-paddle-transaction.php");
    let response = state
        .cloud
        .client()
        .post(&url)
        .bearer_auth(code)
        .json(&json!({ "plan": plan }))
        .send()
        .await;
    match response {
        Ok(response) => forward(response).await,
        Err(error) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "success": false, "error": error.to_string() }),
        ),
    }
}

/// Answers `POST /efbx/billing/upgrade-preview`.
///
/// The original asks the backend for the preview of the upgrade of the
/// account to the plan that the body names.
pub(crate) async fn upgrade_preview(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/billing/upgrade-preview");
    }

    let Some(code) = state.root_access_code() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "Not signed in" }),
        );
    };

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "success": false, "error": "invalid_json" }),
            )
        }
    };
    let plan = match plan_of(&body) {
        Ok(plan) => plan,
        Err(PlanError::InvalidJson) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "success": false, "error": "invalid_json" }),
            )
        }
        Err(PlanError::Missing) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "success": false, "error": "invalid_plan" }),
            )
        }
    };
    if !matches!(plan.as_str(), "premium_monthly" | "premium_annual") {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_plan" }),
        );
    }

    let Some(origin) = state.billing_api_origin() else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "success": false, "error": "billing_api_unavailable" }),
        );
    };
    let url = format!("{origin}preview-paddle-upgrade.php");
    let response = state
        .cloud
        .client()
        .post(&url)
        .bearer_auth(code)
        .json(&json!({ "plan": plan }))
        .send()
        .await;
    match response {
        Ok(response) => forward(response).await,
        Err(error) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "success": false, "error": error.to_string() }),
        ),
    }
}

/// Answers `POST /efbx/billing/refresh-apps`.
///
/// The original refreshes the catalogue of the applications of the account
/// after the rights of the account changed, so that the applications that the
/// pilot bought appear at once.
pub(crate) async fn refresh_apps(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/billing/refresh-apps");
    }

    let Some(session) = state.verified_account_session() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "sign_in_required" }),
        );
    };
    // The original needs the identifier of the account to be a number, so
    // that it may ask the backend for the catalogue of the account.
    if session.user_id.trim().parse::<i64>().is_err() {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "sign_in_required" }),
        );
    }

    match state.refresh_app_catalogue().await {
        Ok(()) => json_response(StatusCode::OK, json!({ "success": true })),
        Err(super::SessionError::SignInRequired) => json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "sign_in_required" }),
        ),
        Err(error) => {
            tracing::warn!(%error, "the applications of the account could not be refreshed");
            json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "success": false, "error": "app_refresh_failed" }),
            )
        }
    }
}

/// The flow of the portal of the payment method.
///
/// The original reads the flow of the body of the request and it falls back
/// to the flow `manage` when the body does not name one.
fn flow_of(body: &str) -> Option<String> {
    let document: Value = serde_json::from_str(body).ok()?;
    let flow = document
        .get("flow")
        .map(|value| super::json_text(Some(value)))
        .unwrap_or_default()
        .trim()
        .to_owned();
    if flow.is_empty() {
        Some("manage".to_owned())
    } else {
        Some(flow)
    }
}

/// The failure of the reading of the plan of the payment.
enum PlanError {
    /// The body of the request is not a document of JSON.
    InvalidJson,
    /// The body of the request does not name a plan.
    Missing,
}

/// The plan of the payment.
///
/// The original reads the plan of the body of the request and it refuses the
/// request when the body does not name one.
fn plan_of(body: &str) -> Result<String, PlanError> {
    let document: Value = serde_json::from_str(body).map_err(|_| PlanError::InvalidJson)?;
    let plan = document
        .get("plan")
        .map(|value| super::json_text(Some(value)))
        .unwrap_or_default()
        .trim()
        .to_owned();
    if plan.is_empty() {
        return Err(PlanError::Missing);
    }
    Ok(plan)
}

/// Reads the body of a request.
async fn read_body(request: Request) -> Result<String, ()> {
    let bytes = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .map_err(|_| ())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Forwards the answer of the backend of the billing.
///
/// The original copies the state and the body of the answer of the backend
/// into the answer of the route.
async fn forward(response: reqwest::Response) -> Response {
    let status = response.status();
    let body = response.bytes().await.unwrap_or_default();
    raw_json_response(status, body.to_vec())
}

/// A JSON response of the routes of the billing.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    raw_json_response(status, body)
}

/// A response that forwards the body of the backend.
fn raw_json_response(status: StatusCode, body: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// Marks a response of the routes of the billing as private.
///
/// The original sets the header before it writes the body, so every answer
/// of the route carries it.
fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::{flow_of, plan_of, PlanError};

    #[test]
    fn reads_the_flow_of_the_portal() {
        assert_eq!(flow_of(r#"{"flow":"cancel"}"#).as_deref(), Some("cancel"));
        assert_eq!(flow_of(r#"{}"#).as_deref(), Some("manage"));
        assert_eq!(flow_of(r#"{"flow":"  "}"#).as_deref(), Some("manage"));
        assert_eq!(flow_of("not json"), None);
    }

    #[test]
    fn reads_the_plan_of_the_payment() {
        assert_eq!(
            plan_of(r#"{"plan":"premium_monthly"}"#).ok().as_deref(),
            Some("premium_monthly")
        );
        assert!(matches!(plan_of(r#"{}"#), Err(PlanError::Missing)));
        assert!(matches!(plan_of("not json"), Err(PlanError::InvalidJson)));
    }
}
