//! The account session route of the connector.
//!
//! `GET /efbx/auth/session` publishes the verified account session. The
//! original connector validates the access token again before it answers,
//! and it reports `401` when no account is signed in and `503` when the
//! backend could not be reached.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::json;

use super::frontend_api::unknown_post_endpoint;
use super::verified_session::AUTHENTICATION_UNAVAILABLE;
use super::AppState;

/// The response of `GET /efbx/auth/session`.
pub(crate) async fn verified_session(State(state): State<AppState>, method: Method) -> Response {
    if method == Method::POST {
        return unknown_post_endpoint("/efbx/auth/session");
    }

    let (session, failure) = state.verified_session.snapshot();
    let mut response = match session {
        Some(session) => json_response(session.to_json()),
        None => {
            let mut response = json_response(json!({ "status": "invalid", "error": failure }));
            *response.status_mut() = if failure == AUTHENTICATION_UNAVAILABLE {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::UNAUTHORIZED
            };
            response
        }
    };

    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// A JSON response with the content type of the original connector.
fn json_response(value: serde_json::Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}
