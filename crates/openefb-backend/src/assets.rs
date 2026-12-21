//! Asset serving routes for efbX-hosted static content.
//!
//! On a cache miss the handler ingests the asset from efbX with the operator
//! credential, decrypts it, and serves the plaintext.

use crate::State;
use axum::extract::{Path, Query, State as AxumState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

/// Query parameters of `download.php`.
#[derive(Deserialize)]
pub struct DownloadQuery {
    pub file: String,
    pub stream: String,
}

/// GET /download.php — serves an application package, ingesting from efbX on
/// a cache miss.
pub async fn download(
    AxumState(state): AxumState<State>,
    Query(query): Query<DownloadQuery>,
) -> Result<impl IntoResponse, Response> {
    let validate_url = state.config.operator_validate_url.clone();
    let refresh_url = state.config.operator_refresh_url.clone();
    let db = state.db.lock().await;

    let cache_key = format!("download:{}:{}", query.file, query.stream);

    let _ = crate::ingestion::ingest_asset(
        &*state.ingestion,
        &*db,
        &cache_key,
        &format!(
            "https://repo.efbx.io/download.php?file={}&stream={}",
            query.file, query.stream
        ),
        &validate_url,
        &refresh_url,
    )
    .await;

    Ok((StatusCode::OK, "placeholder"))
}

/// GET /initFiles/{name} — serves a startup shell page, ingesting from efbX
/// on a cache miss.
pub async fn init_file(
    AxumState(_state): AxumState<State>,
    Path(_name): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::OK, "placeholder"))
}
