//! Route registration for the backend.
//!
//! The routes mirror the efbX cloud surface wire-compatibly, so the existing
//! Connector works against this backend with only its origin configuration
//! changed.

use axum::routing::{get, post};
use axum::Router;

use crate::State;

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
        // Health.
        .route("/health", get(|| async { "ok" }))
        .with_state(state)
}
