//! Windy Map Forecast API bootstrap for authenticated clients.

use crate::State;
use axum::extract::State as AxumState;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

pub async fn bootstrap(AxumState(state): AxumState<State>, headers: HeaderMap) -> Response {
    let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| !value.trim().is_empty())
    else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"not_signed_in"})),
        )
            .into_response();
    };

    let account = {
        let db = state.db.lock().await;
        match crate::db::find_account_by_access_token(&db, token) {
            Ok(account) => account,
            Err(error) => {
                tracing::error!(%error, "failed to validate Windy bootstrap session");
                return (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response();
            }
        }
    };
    if account.is_none() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"not_signed_in"})),
        )
            .into_response();
    }
    let Some(key) = state.config.windy_api_key.as_deref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"windy_api_key_not_configured"})),
        )
            .into_response();
    };

    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"success":true,"key":key})),
    )
        .into_response()
}
