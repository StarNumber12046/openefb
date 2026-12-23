//! Generic reverse proxy to efbX for feature-level routes.
//!
//! Feature-level routes (charts, tiles, social, billing, Discord, etc.) are
//! served by proxying to efbX with the Instance operator's credential. The
//! response is forwarded verbatim, preserving wire compatibility with the
//! unchanged efbX frontend.

use crate::State;
use axum::extract::{Path, Query, State as AxumState};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use http::header;
use reqwest::Client;
use serde_json::Value;
use std::collections::BTreeMap;
use tracing::{debug, warn};

/// Forwards a request to efbX with the operator's bearer token.
///
/// Returns the upstream status, headers, and body verbatim.
async fn proxy_to_efbx(
    state: &State,
    method: reqwest::Method,
    url: &str,
    query: Option<&[(String, String)]>,
    body: Option<Bytes>,
) -> Result<Response, StatusCode> {
    let client = &state.ingestion_client;
    let token = state
        .ingestion
        .access_token()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    let Some(token) = token else {
        return Err(StatusCode::UNAUTHORIZED);
    };

    let mut request = client.request(method, url).bearer_auth(&token);

    if let Some(query) = query {
        request = request.query(query);
    }

    if let Some(body) = body {
        request = request.body(body);
    }

    let response = request.send().await.map_err(|_| StatusCode::BAD_GATEWAY)?;

    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.bytes().await.map_err(|_| StatusCode::BAD_GATEWAY)?;

    let mut response = Response::new(bytes.into());
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}

/// Bytes type alias.
type Bytes = bytes::Bytes;

#[cfg(test)]
mod tests {}
