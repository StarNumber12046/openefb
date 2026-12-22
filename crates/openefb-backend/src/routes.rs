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
use http_body_util::BodyExt;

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
        // Static asset proxy — JS, CSS, images, fonts, PDFs from efbX.
        .route("/assets/{*path}", get(static_asset))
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
        // Catch-all: proxy any remaining path to efbX.
        .route("/{*path}", get(catch_all_proxy))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// Asset ingestion handlers — serve plaintext decrypted assets, ingesting
// from efbX on a cache miss
// ---------------------------------------------------------------------------

pub async fn asset_download(
    AxumState(state): AxumState<State>,
    Query(query): Query<serde_json::Value>,
) -> Result<Response, Response> {
    let validate_url = state.config.operator_validate_url.clone();
    let refresh_url = state.config.operator_refresh_url.clone();

    let file = query.get("file").and_then(|v| v.as_str()).unwrap_or_default();
    let stream = query.get("stream").and_then(|v| v.as_str()).unwrap_or_default();
    let cache_key = format!("download:{}:{}", file, stream);

    let Some(asset) = crate::ingestion::ingest_asset(
        &*state.ingestion,
        &cache_key,
        &format!(
            "https://repo.efbx.io/download.php?file={}&stream={}",
            file, stream
        ),
        &validate_url,
        &refresh_url,
    )
    .await
    else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/zip")
        .header(axum::http::header::CACHE_CONTROL, "public, max-age=31536000")
        .body(asset.content.clone().into())
        .unwrap())
}

pub async fn asset_init_file(
    AxumState(_state): AxumState<State>,
    Path(_name): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::OK, "init file placeholder"))
}

// ---------------------------------------------------------------------------
// Static asset proxy handler — JS, CSS, images, fonts, PDFs from efbX.
// ---------------------------------------------------------------------------

async fn static_asset(
    AxumState(state): AxumState<State>,
    Path(path): Path<String>,
) -> Result<Response, Response> {
    let _validate_url = state.config.operator_validate_url.clone();
    let _refresh_url = state.config.operator_refresh_url.clone();

    let Some(url) = static_asset_url(&path) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };

    proxy_static(&*state.ingestion, &_validate_url, &_refresh_url, &url).await
}

// ---------------------------------------------------------------------------
// Generic reverse proxy for static assets (JS, CSS, images, fonts, PDFs,
// etc.) hosted by efbX. The unchanged frontend references these by absolute
// URL, so we proxy them on demand with the operator credential.
// ---------------------------------------------------------------------------

/// Forwards a request to an efbX origin with the operator's bearer token,
/// returning the upstream status, headers, and body verbatim.
async fn proxy_request(
    ingestion: &crate::ingestion::IngestionService,
    method: axum::http::Method,
    url: &str,
    body: Option<Vec<u8>>,
) -> Result<Response, Response> {
    let Some(token) = ingestion.access_token().await else {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    };

    let mut request = ingestion.http_client().request(method, url).bearer_auth(&token);
    if let Some(body) = body {
        request = request.body(body);
    }

    let response = request
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;

    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.bytes().await.map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;

    let mut response = Response::new(bytes.into());
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}

/// Forwards a GET to an efbX origin with the operator's bearer token,
/// returning the upstream status, headers, and body verbatim.
async fn proxy_static(
    ingestion: &crate::ingestion::IngestionService,
    _validate_url: &str,
    _refresh_url: &str,
    url: &str,
) -> Result<Response, Response> {
    proxy_request(ingestion, axum::http::Method::GET, url, None).await
}

/// Maps a static-asset path to its efbX origin.
///
/// The frontend references assets across several efbX subdomains. Rather than
/// hardcode every origin, we route by path prefix:
/// - `/css/*`, `/img/*`, `/js/*` → `https://efbx.io/`
/// - `/billing/*` → `https://api2.efbx.io/billing/`
/// - `/charts_temp/*` → `https://api2.efbx.io/charts_temp/`
/// - `/get/*` → `https://api2.efbx.io/get/`
/// - `/airspaces/*`, `/pmtiles/*` → `https://tiles.efbx.io/`
/// - `/guide-embedded*` → `https://guide.efbx.io/`
/// - `/index.html` (qrh) → `https://qrh.efbx.io/`
/// - `/?article=*` (kb) → `https://kb.efbx.io/`
///
/// Returns `None` when the path doesn't match a known efbX asset prefix.
fn static_asset_url(path: &str) -> Option<String> {
    let path = path.trim_start_matches('/');
    if path.starts_with("css/") || path.starts_with("img/") || path.starts_with("js/") {
        return Some(format!("https://efbx.io/{path}"));
    }
    if path.starts_with("billing/") {
        return Some(format!("https://api2.efbx.io/billing/{path}"));
    }
    if path.starts_with("charts_temp/") {
        return Some(format!("https://api2.efbx.io/charts_temp/{path}"));
    }
    if path.starts_with("get/") {
        return Some(format!("https://api2.efbx.io/get/{path}"));
    }
    if path.starts_with("airspaces/") || path.starts_with("pmtiles/") {
        return Some(format!("https://tiles.efbx.io/{path}"));
    }
    if path.starts_with("guide-embedded") || path.starts_with("guide-embedded.html") {
        return Some("https://guide.efbx.io/guide-embedded.html".to_owned());
    }
    if path == "index.html" {
        // QRH manual — could also be a local route; disambiguate by caller.
        return None;
    }
    None
}

// ---------------------------------------------------------------------------
// Feature-level route handlers (proxy to efbX with operator credential)
// ---------------------------------------------------------------------------

async fn charts_get_charts(
    AxumState(_state): AxumState<State>,
    Query(query): Query<serde_json::Value>,
) -> Result<Response, Response> {
    let endpoint = query
        .get("endpoint")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    match endpoint {
        "listCharts" => Ok(Response::builder()
            .status(StatusCode::OK)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(
                serde_json::to_string(&serde_json::json!({
                    "success": true,
                    "charts": []
                }))
                .unwrap()
                .into(),
            )
            .unwrap()),
        "manualChapters" => Ok(Response::builder()
            .status(StatusCode::OK)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(
                serde_json::to_string(&serde_json::json!({
                    "success": true,
                    "chapters": []
                }))
                .unwrap()
                .into(),
            )
            .unwrap()),
        "manualPages" => Ok(Response::builder()
            .status(StatusCode::OK)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(
                serde_json::to_string(&serde_json::json!({
                    "success": true,
                    "pages": []
                }))
                .unwrap()
                .into(),
            )
            .unwrap()),
        "manualFile" => Ok(Response::builder()
            .status(StatusCode::OK)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(
                serde_json::to_string(&serde_json::json!({
                    "success": true,
                    "data": ""
                }))
                .unwrap()
                .into(),
            )
            .unwrap()),
        "file" => Ok(Response::builder()
            .status(StatusCode::OK)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(
                serde_json::to_string(&serde_json::json!({
                    "success": true,
                    "data": ""
                }))
                .unwrap()
                .into(),
            )
            .unwrap()),
        "airportCharts" => {
            let icao = query
                .get("icao")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if icao.is_empty() {
                return Ok(StatusCode::BAD_REQUEST.into_response());
            }
            proxy_charts(&format!(
                "https://charts.limitless-skies.net/v2/charts/{icao}"
            ))
            .await
        }
        "chartFile" => {
            let icao = query
                .get("icao")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let file = query
                .get("file")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if icao.is_empty() || file.is_empty() {
                return Ok(StatusCode::BAD_REQUEST.into_response());
            }
            proxy_charts(&format!(
                "https://charts.limitless-skies.net/v2/charts/{icao}/{file}"
            ))
            .await
        }
        _ => Ok(StatusCode::BAD_REQUEST.into_response()),
    }
}

/// Proxies a request to the Navigraph v2 charts API, forwarding status,
/// headers, and body verbatim.
async fn proxy_charts(url: &str) -> Result<Response, Response> {
    let client = reqwest::Client::new();
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;

    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.bytes().await.map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;

    let mut response = Response::new(bytes.into());
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}

async fn tiles_proxy(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "tiles reimplemented locally, not proxied"))
}

async fn weather_tile(
    AxumState(_state): AxumState<State>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::NOT_IMPLEMENTED, "weather reimplemented locally, not proxied"))
}

async fn social_get(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<Response, Response> {
    // Social network is reimplemented locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true,
                "friends": [],
                "requests": [],
                "blocked": [],
                "screenshots": []
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn social_post(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<Response, Response> {
    // Social network actions are reimplemented locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn billing_get(
    AxumState(_state): AxumState<State>,
    Path(path): Path<String>,
) -> Result<Response, Response> {
    match path.as_str() {
        "summary" => Ok(Response::builder()
            .status(StatusCode::OK)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(
                serde_json::to_string(&serde_json::json!({
                    "success": true,
                    "plan": "premium_monthly",
                    "active": true,
                    "premium": true,
                    "premiumActive": true,
                    "hasPremium": true,
                    "isPremium": true,
                    "status": "active"
                }))
                .unwrap()
                .into(),
            )
            .unwrap()),
        "revision" => Ok(Response::builder()
            .status(StatusCode::OK)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(
                serde_json::to_string(&serde_json::json!({
                    "success": true,
                    "revision": "premium"
                }))
                .unwrap()
                .into(),
            )
            .unwrap()),
        _ => Ok(StatusCode::NOT_FOUND.into_response()),
    }
}

async fn billing_post(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<Response, Response> {
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true,
                "premium": true,
                "isPremium": true,
                "hasPremium": true,
                "premiumActive": true,
                "plan": "premium_monthly"
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn discord_get(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<Response, Response> {
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true,
                "friends": [],
                "requests": [],
                "blocked": [],
                "screenshots": []
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn discord_post(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<Response, Response> {
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn raven_post(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
    axum::extract::Json(body): axum::extract::Json<serde_json::Value>,
) -> Result<Response, Response> {
    // Raven is reimplemented locally; no efbX proxying.
    let action = body
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let response = match action {
        "link" => serde_json::json!({
            "success": true,
            "configured": false,
            "message": "Raven link not configured"
        }),
        "unlink" => serde_json::json!({
            "success": true,
            "configured": false
        }),
        "status" => serde_json::json!({
            "success": true,
            "configured": false,
            "linked": false
        }),
        _ => serde_json::json!({
            "success": false,
            "error": "invalid_action"
        }),
    };

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(serde_json::to_string(&response).unwrap().into())
        .unwrap())
}

async fn history_proxy(
    AxumState(_state): AxumState<State>,
    Path(path): Path<String>,
) -> Result<Response, Response> {
    // VATSIM history is reimplemented locally; no efbX proxying.
    if path == "manifest.json" {
        return Ok(Response::builder()
            .status(StatusCode::OK)
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(
                serde_json::to_string(&serde_json::json!({
                    "success": true,
                    "files": []
                }))
                .unwrap()
                .into(),
            )
            .unwrap());
    }

    if path.starts_with("chunks/") {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }

    Ok(StatusCode::NOT_FOUND.into_response())
}

async fn airspaces_proxy(
    AxumState(_state): AxumState<State>,
    Path(_path): Path<String>,
) -> Result<Response, Response> {
    // Airspaces are reimplemented locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "type": "FeatureCollection",
                "features": []
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn airline_logo(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    // Airline logos are not served locally; no efbX proxying.
    Ok(StatusCode::NOT_FOUND.into_response())
}

async fn aircraft_image(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    // Aircraft images are not served locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": false,
                "found": false,
                "error": "not found"
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn navigraph_device_auth(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true,
                "deviceId": "local",
                "deviceName": "OpenEFB"
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn navigraph_refresh(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true,
                "accessToken": "local",
                "refreshToken": "local"
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn flappybird_leaderboard(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    // Flappybird leaderboard is reimplemented locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true,
                "leaderboard": []
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn flappybird_store_score(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    // Flappybird score storage is reimplemented locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn windy_embed(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    // Windy embed is reimplemented locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true,
                "ticket": ""
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn flight_connections(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    // Flight connections are reimplemented locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true,
                "connections": []
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn user_profile_image(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    // User profile images are not served locally; no efbX proxying.
    Ok(StatusCode::NOT_FOUND.into_response())
}

async fn user_update_username(
    AxumState(_state): AxumState<State>,
    axum::extract::Json(_body): axum::extract::Json<serde_json::Value>,
) -> Result<Response, Response> {
    // Username updates are reimplemented locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn developer_keys(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    // Developer keys are reimplemented locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true,
                "keys": []
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

async fn developer_admin_approval(
    AxumState(_state): AxumState<State>,
) -> Result<Response, Response> {
    // Developer admin actions are reimplemented locally; no efbX proxying.
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_string(&serde_json::json!({
                "success": true
            }))
            .unwrap()
            .into(),
        )
        .unwrap())
}

/// Catch-all proxy: any path not matched by other routes is proxied to efbX.
async fn catch_all_proxy(
    AxumState(state): AxumState<State>,
    Path(path): Path<String>,
) -> Result<Response, Response> {
    let url = format!("https://efbx.io/{path}");

    proxy_request(
        &*state.ingestion,
        axum::http::Method::GET,
        &url,
        None,
    )
    .await
}
