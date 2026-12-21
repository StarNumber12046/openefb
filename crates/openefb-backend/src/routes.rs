//! Route registration for the backend.
//!
//! The routes mirror the efbX cloud surface wire-compatibly, so the existing
//! Connector works against this backend with only its origin configuration
//! changed. Feature-level routes proxy to efbX with the operator credential.

use axum::extract::{Path, Query, State as AxumState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;

use crate::State;

// ---------------------------------------------------------------------------
// Boot-critical routes (handled by dedicated modules)
// ---------------------------------------------------------------------------

pub fn routes(state: State) -> Router {
    Router::new()
        // Account session (efbX cloud auth surface).
        .route("/auth/validate.php", get(crate::auth::validate))
        .route("/auth/refreshTokens.php", post(crate::auth::refresh_tokens))
        // Application stream and catalogue.
        .route("/version/checkVersion.php", post(crate::version::check_version))
        .route("/php/getUserApps.php", get(crate::catalogue::get_user_apps))
        .route("/php/getAppStoreData.php", get(crate::catalogue::get_app_store_data))
        // Application installation and order.
        .route("/apps/addUserApp.php", post(crate::catalogue::add_user_app))
        .route("/apps/removeUserApp.php", post(crate::catalogue::remove_user_app))
        .route("/php/updateUserApp.php", post(crate::catalogue::update_user_app))
        // Install stream.
        .route("/stream/update.php", get(crate::catalogue::stream_update_get))
        .route("/stream/update.php", post(crate::catalogue::stream_update_post))
        // Local account management (backend-owned sign-in).
        .route("/signup", post(crate::auth::signup))
        .route("/signin", post(crate::auth::signin))
        .route("/token", post(crate::auth::token))
        // Asset ingestion (efbX-hosted static content).
        .route("/download.php", get(asset_download))
        .route("/initFiles/{name}", get(asset_init_file))
        // Feature-level routes (proxy to efbX with operator credential).
        .route("/charts/getCharts.php", get(charts_get_charts))
        .route("/tiles/{*path}", get(tiles_proxy))
        .route("/weather/tile.php", get(weather_tile))
        .route("/social/{*path}", get(social_get).post(social_post))
        .route("/billing/{*path}", get(billing_get).post(billing_post))
        .route("/discord/{*path}", get(discord_get).post(discord_post))
        .route("/raven/{*path}", post(raven_post))
        .route("/history/v1/{*path}", get(history_proxy))
        .route("/airspaces/{*path}", get(airspaces_proxy))
        .route("/get/airlineLogo.php", get(airline_logo))
        .route("/get/planespottersImage.php", post(aircraft_image))
        .route("/php/simbriefDeviceAuth.php", post(navigraph_device_auth))
        .route("/php/refreshAccessToken.php", post(navigraph_refresh))
        .route("/get/flappybirdLeaderboard.php", get(flappybird_leaderboard))
        .route("/php/flappybirdStoreScore.php", post(flappybird_store_score))
        .route("/windy/embed-ticket.php", get(windy_embed))
        .route("/flight/connections.php", get(flight_connections))
        .route("/user/updateProfileImage.php", post(user_profile_image))
        .route("/user/updateUsername.php", post(user_update_username))
        .route("/developer/keys.php", get(developer_keys).post(developer_keys).delete(developer_keys))
        .route("/developer/admin-approval.php", post(developer_admin_approval))
        // Health.
        .route("/health", get(|| async { "ok" }))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// Asset ingestion handlers (placeholder bodies — ingestion logic is wired
// in Stage 4 once the operator credential flow is exercised end-to-end)
// ---------------------------------------------------------------------------

async fn asset_download(
    AxumState(_state): AxumState<State>,
    Query(_query): Query<crate::assets::DownloadQuery>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::OK, "asset download placeholder"))
}

async fn asset_init_file(
    AxumState(_state): AxumState<State>,
    Path(_name): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::OK, "init file placeholder"))
}

// ---------------------------------------------------------------------------
// Feature-level route handlers (proxy to efbX with operator credential)
// ---------------------------------------------------------------------------

async fn charts_get_charts(
    AxumState(state): AxumState<State>,
    Query(query): Query<serde_json::Value>,
) -> Result<impl IntoResponse, Response> {
    let _state = state;
    let _query = query;
    Ok((StatusCode::NOT_IMPLEMENTED, "charts proxy not yet implemented"))
}

async fn tiles_proxy(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "tiles proxy not yet implemented"))
}

async fn weather_tile(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "weather tile proxy not yet implemented"))
}

async fn social_get(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "social GET proxy not yet implemented"))
}

async fn social_post(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "social POST proxy not yet implemented"))
}

async fn billing_get(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "billing GET proxy not yet implemented"))
}

async fn billing_post(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "billing POST proxy not yet implemented"))
}

async fn discord_get(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "discord GET proxy not yet implemented"))
}

async fn discord_post(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "discord POST proxy not yet implemented"))
}

async fn raven_post(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "raven proxy not yet implemented"))
}

async fn history_proxy(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "history proxy not yet implemented"))
}

async fn airspaces_proxy(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "airspaces proxy not yet implemented"))
}

async fn airline_logo(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "airline logo proxy not yet implemented"))
}

async fn aircraft_image(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "aircraft image proxy not yet implemented"))
}

async fn navigraph_device_auth(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "navigraph device auth proxy not yet implemented"))
}

async fn navigraph_refresh(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "navigraph refresh proxy not yet implemented"))
}

async fn flappybird_leaderboard(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "flappybird leaderboard proxy not yet implemented"))
}

async fn flappybird_store_score(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "flappybird store score proxy not yet implemented"))
}

async fn windy_embed(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "windy embed proxy not yet implemented"))
}

async fn flight_connections(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "flight connections proxy not yet implemented"))
}

async fn user_profile_image(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "user profile image proxy not yet implemented"))
}

async fn user_update_username(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "user update username proxy not yet implemented"))
}

async fn developer_keys(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "developer keys proxy not yet implemented"))
}

async fn developer_admin_approval(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "developer admin approval proxy not yet implemented"))
}
