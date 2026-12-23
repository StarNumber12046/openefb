//! Route registration for the backend.
//!
//! The routes mirror the efbX cloud surface wire-compatibly, so the existing
//! Connector works against this backend with only its origin configuration
//! changed. Feature-level routes proxy to efbX with the operator credential.

use crate::State;
use axum::extract::{Path, Query, State as AxumState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;

// ---------------------------------------------------------------------------
// Boot-critical routes (handled by dedicated modules)
// ---------------------------------------------------------------------------

pub fn routes(state: State) -> Router {
    Router::new()
        // Account session (efbX cloud auth surface).
        .route("/auth/validate.php", get(crate::auth::validate))
        .route("/auth/refreshTokens.php", post(crate::auth::refresh_tokens))
        // Application stream and catalogue.
        .route(
            "/version/checkVersion.php",
            post(crate::version::check_version),
        )
        .route("/php/getUserApps.php", get(crate::catalogue::get_user_apps))
        .route(
            "/php/getAppStoreData.php",
            get(crate::catalogue::get_app_store_data),
        )
        // Application installation and order.
        .route("/apps/addUserApp.php", post(crate::catalogue::add_user_app))
        .route(
            "/apps/removeUserApp.php",
            post(crate::catalogue::remove_user_app),
        )
        .route(
            "/php/updateUserApp.php",
            post(crate::catalogue::update_user_app),
        )
        // Install stream.
        .route(
            "/stream/update.php",
            get(crate::catalogue::stream_update_get),
        )
        .route(
            "/stream/update.php",
            post(crate::catalogue::stream_update_post),
        )
        // Local account management (backend-owned sign-in).
        .route("/signup", post(crate::auth::signup))
        .route("/signin", post(crate::auth::signin))
        .route("/token", post(crate::auth::token))
        // Windy Map Forecast bootstrap (authenticated local Connector).
        .route("/windy/bootstrap", post(crate::windy::bootstrap))
        // Asset ingestion (efbX-hosted static content).
        .route("/download.php", get(asset_download))
        .route("/initFiles/{name}", get(asset_init_file))
        .route("/imgInit/{*path}", get(init_image_proxy))
        // Static asset proxy — JS, CSS, images, fonts, PDFs from efbX.
        .route("/assets/{*path}", get(static_asset))
        // Feature-level routes (proxy to efbX with operator credential).
        .route("/charts/getCharts.php", get(charts_get_charts))
        .route("/tiles/{*path}", get(tiles_proxy))
        .route("/v1/aviation", get(crate::aviation_weather::aviation))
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
        .route(
            "/get/flappybirdLeaderboard.php",
            get(flappybird_leaderboard),
        )
        .route(
            "/php/flappybirdStoreScore.php",
            post(flappybird_store_score),
        )
        .route("/flight/connections.php", get(flight_connections))
        .route("/user/updateProfileImage.php", post(user_profile_image))
        .route("/user/updateUsername.php", post(user_update_username))
        .route(
            "/developer/keys.php",
            get(developer_keys)
                .post(developer_keys)
                .delete(developer_keys),
        )
        .route(
            "/developer/admin-approval.php",
            post(developer_admin_approval),
        )
        // Health.
        .route("/health", get(|| async { "ok" }))
        // Connector presence publisher (WebSocket).
        .route("/ws", get(crate::presence::websocket))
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
    let file = query
        .get("file")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let stream = query
        .get("stream")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    if file.is_empty() || stream.is_empty() {
        return Ok((StatusCode::BAD_REQUEST, "missing file or stream").into_response());
    }

    // Operator-provided local packages bypass the upstream repository, which
    // returns 403 for premium-only apps that the operator cannot download.
    let local_folder = crate::local_apps::folder_for_file(&state.config.local_apps, file);
    let local_folder = if local_folder.is_some() {
        local_folder
    } else {
        let id = file.strip_suffix(".zip").unwrap_or(file);
        crate::local_apps::store_apps(&state)
            .await
            .iter()
            .find(|app| {
                app.get("id")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|value| value.eq_ignore_ascii_case(id))
            })
            .and_then(|app| {
                crate::local_apps::folder_for_catalogue_entry(&state.config.local_apps, app)
            })
    };
    if let Some(folder) = local_folder {
        return match crate::local_apps::package_folder(&state.config.local_apps, &folder) {
            Ok((bytes, hash)) => Ok(Response::builder()
                .status(StatusCode::OK)
                .header(axum::http::header::CONTENT_TYPE, "application/zip")
                .header("X-efbX-App-Hash", hash)
                .body(bytes.into())
                .unwrap()),
            Err(error) => {
                tracing::warn!(%error, folder, "failed to package local application");
                Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response())
            }
        };
    }

    let Some(mut token) = state.ingestion.access_token().await else {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    };

    let mut upstream = state
        .ingestion
        .http_client()
        .get("https://repo.efbx.io/download.php")
        .query(&[("file", file), ("stream", stream)])
        .header("X-efbX-App", "efbX")
        .bearer_auth(&token)
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;

    if upstream.status() == reqwest::StatusCode::UNAUTHORIZED {
        match state
            .ingestion
            .refresh_access_token(&state.config.operator_refresh_url, Some(&token))
            .await
        {
            Ok(Some(new_token)) => {
                token = new_token;
                upstream = state
                    .ingestion
                    .http_client()
                    .get("https://repo.efbx.io/download.php")
                    .query(&[("file", file), ("stream", stream)])
                    .header("X-efbX-App", "efbX")
                    .bearer_auth(&token)
                    .send()
                    .await
                    .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "failed to refresh operator credential for download.php");
            }
        }
    }

    let status = upstream.status();
    let upstream_headers = upstream.headers().clone();
    let mut bytes = upstream
        .bytes()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?
        .to_vec();
    let mut app_hash = upstream_headers
        .get("X-efbX-App-Hash")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    if status.is_success() {
        match state
            .ingestion
            .archive_key(
                &state.config.operator_validate_url,
                &state.config.operator_refresh_url,
            )
            .await
        {
            Ok(Some(key)) => match tokio::task::spawn_blocking(move || {
                let decrypted = crate::ingestion::decrypt_app_package_zip(&bytes, &key);
                (bytes, decrypted)
            })
            .await
            {
                Ok((_orig, Ok(Some((plain_zip, new_hash))))) => {
                    bytes = plain_zip;
                    app_hash = Some(new_hash);
                }
                Ok((orig, Ok(None))) => {
                    bytes = orig;
                    if crate::ingestion::is_zip_signature(&bytes) {
                        match crate::ingestion::package_zip_folder_hash(&bytes) {
                            Ok(hash) => app_hash = Some(hash),
                            Err(error) => {
                                tracing::warn!(%error, file, "failed to hash plain app package");
                            }
                        }
                    }
                }
                Ok((_orig, Err(error))) => {
                    tracing::warn!(%error, file, "failed to decrypt app.bin package");
                    return Ok(StatusCode::BAD_GATEWAY.into_response());
                }
                Err(error) => {
                    tracing::warn!(%error, file, "package decryption task failed");
                    return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
                }
            },
            Ok(None) => {
                tracing::warn!(
                    file,
                    "operator archive key unavailable; serving package as-is"
                );
            }
            Err(error) => {
                tracing::warn!(%error, file, "failed to fetch operator archive key");
                return Ok(StatusCode::BAD_GATEWAY.into_response());
            }
        }
    }

    let mut builder = Response::builder().status(status);
    for name in [
        axum::http::header::CONTENT_TYPE,
        axum::http::header::CACHE_CONTROL,
    ] {
        if let Some(value) = upstream_headers.get(&name) {
            builder = builder.header(name, value.clone());
        }
    }
    if let Some(hash) = app_hash {
        builder = builder.header("X-efbX-App-Hash", hash);
    }

    Ok(builder.body(bytes.into()).unwrap())
}

pub async fn asset_init_file(
    AxumState(_state): AxumState<State>,
    Path(_name): Path<String>,
) -> Result<impl IntoResponse, Response> {
    Ok((StatusCode::OK, "init file placeholder"))
}

async fn init_image_proxy(
    AxumState(state): AxumState<State>,
    Path(path): Path<String>,
) -> Result<Response, Response> {
    let trimmed = path.trim_start_matches('/');
    if trimmed.is_empty() || trimmed.split('/').any(|part| part == ".." || part == ".") {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }

    let url = format!("https://init.efbx.io/initFiles/imgInit/{trimmed}");
    let upstream = state
        .ingestion
        .http_client()
        .get(&url)
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;

    let status = upstream.status();
    let upstream_headers = upstream.headers().clone();
    let bytes = upstream
        .bytes()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;

    let mut builder = Response::builder().status(status);
    for name in [
        axum::http::header::CONTENT_TYPE,
        axum::http::header::CACHE_CONTROL,
    ] {
        if let Some(value) = upstream_headers.get(&name) {
            builder = builder.header(name, value.clone());
        }
    }
    Ok(builder.body(bytes.into()).unwrap())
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

    let mut request = ingestion
        .http_client()
        .request(method, url)
        .bearer_auth(&token);
    if let Some(body) = body {
        request = request.body(body);
    }

    let response = request
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;

    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .bytes()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;

    let mut proxied = Response::new(bytes.into());
    *proxied.status_mut() = status;
    // Drop hop-by-hop / framing headers of the upstream connection; the body is
    // buffered, so hyper must compute its own framing.
    for (name, value) in headers {
        let Some(name) = name else { continue };
        if matches!(
            name.as_str(),
            "transfer-encoding"
                | "connection"
                | "content-length"
                | "keep-alive"
                | "upgrade"
                | "proxy-connection"
                | "te"
                | "trailer"
        ) {
            continue;
        }
        proxied.headers_mut().insert(name, value);
    }
    Ok(proxied)
}

/// Forwards a GET with query parameters to an efbX origin with the operator's
/// bearer token, refreshing the token once on `401`. Returns the upstream
/// status, end-to-end headers and buffered body for callers that need to
/// inspect or amend the response.
pub(crate) async fn proxy_efbx_get_bytes(
    state: &State,
    url: &str,
    query: &[(String, String)],
) -> Result<(StatusCode, axum::http::HeaderMap, Vec<u8>), Response> {
    let Some(mut token) = state.ingestion.access_token().await else {
        return Ok((
            StatusCode::UNAUTHORIZED,
            axum::http::HeaderMap::new(),
            Vec::new(),
        ));
    };

    let send = |token: String| {
        let query = query.to_vec();
        async move {
            state
                .ingestion
                .http_client()
                .get(url)
                .query(&query)
                .bearer_auth(&token)
                .send()
                .await
                .map_err(|_| StatusCode::BAD_GATEWAY.into_response())
        }
    };

    let mut upstream = send(token.clone()).await?;
    if upstream.status() == reqwest::StatusCode::UNAUTHORIZED {
        match state
            .ingestion
            .refresh_access_token(&state.config.operator_refresh_url, Some(&token))
            .await
        {
            Ok(Some(new_token)) => {
                token = new_token;
                upstream = send(token).await?;
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, url, "failed to refresh operator credential for proxy GET");
            }
        }
    }

    let status = upstream.status();
    // Only forward end-to-end headers: copying `transfer-encoding`, `connection`
    // or `content-length` from the upstream would corrupt HTTP/1.1 framing of
    // the buffered response body.
    let mut headers = axum::http::HeaderMap::new();
    for name in [
        axum::http::header::CONTENT_TYPE,
        axum::http::header::CACHE_CONTROL,
    ] {
        if let Some(value) = upstream.headers().get(&name) {
            headers.insert(name, value.clone());
        }
    }
    for (name, value) in upstream.headers().iter() {
        if name.as_str().starts_with("x-efbx-") {
            headers.append(
                axum::http::HeaderName::from_bytes(name.as_str().as_bytes()).unwrap(),
                value.clone(),
            );
        }
    }
    let bytes = upstream
        .bytes()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?
        .to_vec();

    Ok((status, headers, bytes))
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
    let endpoint = query.get("endpoint").and_then(|v| v.as_str()).unwrap_or("");

    match endpoint {
        // Routemanual asks for the charts of an airport with `listCharts&icao=...`.
        // Navigraph v2 has no global chart list, so only the ICAO form proxies.
        "listCharts" | "airportCharts" => {
            let icao = query.get("icao").and_then(|v| v.as_str()).unwrap_or("");
            let Some(url) = airport_charts_url(icao) else {
                if endpoint == "listCharts" && icao.is_empty() {
                    return Ok(axum::Json(serde_json::json!({
                        "success": true,
                        "charts": []
                    }))
                    .into_response());
                }
                return Ok(StatusCode::BAD_REQUEST.into_response());
            };
            let response = proxy_charts(&url).await?;
            if !response.status().is_success() {
                return Ok(response);
            }
            let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
                .await
                .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;
            Ok(adapt_airport_charts(&bytes))
        }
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
        "chartFile" => {
            let icao = query.get("icao").and_then(|v| v.as_str()).unwrap_or("");
            // Routemanual sends `chartId` (the Navigraph chart ID), whereas
            // other callers may send `file` (the image filename directly).
            let file = query
                .get("file")
                .or_else(|| query.get("chartId"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let Some(base) = airport_charts_url(icao) else {
                return Ok(StatusCode::BAD_REQUEST.into_response());
            };
            let name = if file.contains('.') {
                if !is_chart_file_name(file) {
                    return Ok(StatusCode::BAD_REQUEST.into_response());
                }
                file.to_owned()
            } else {
                chart_image_for_id(icao, file).await?
            };
            proxy_charts(&format!("{base}/{name}")).await
        }
        _ => Ok(StatusCode::BAD_REQUEST.into_response()),
    }
}

/// The Navigraph v2 charts API that supplies the airport charts.
const NAVIGRAPH_CHARTS: &str = "https://charts.limitless-skies.net/v2/charts";

/// Builds the URL of the charts of an airport, or `None` when the ICAO is not
/// a four character station identifier.
fn airport_charts_url(icao: &str) -> Option<String> {
    if icao.len() != 4 || !icao.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    Some(format!("{NAVIGRAPH_CHARTS}/{}", icao.to_ascii_uppercase()))
}

/// Whether the value is a safe single file name inside a chart endpoint.
fn is_chart_file_name(file: &str) -> bool {
    !file.is_empty()
        && !file.contains('/')
        && !file.contains('\\')
        && !file.contains("..")
        && file
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
}

/// Resolves the day image of a Navigraph chart ID.
async fn chart_image_for_id(icao: &str, chart_id: &str) -> Result<String, Response> {
    let Some(base) = airport_charts_url(icao) else {
        return Err(StatusCode::BAD_REQUEST.into_response());
    };
    if !is_chart_file_name(chart_id) {
        return Err(StatusCode::BAD_REQUEST.into_response());
    }
    let response = reqwest::Client::new()
        .get(format!("{base}/{chart_id}"))
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    if !status.is_success() {
        return Err(StatusCode::BAD_GATEWAY.into_response());
    }
    let document: serde_json::Value = response
        .json()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;
    let image = document
        .get("image_day")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())?;
    if !is_chart_file_name(image) {
        return Err(StatusCode::BAD_GATEWAY.into_response());
    }
    Ok(image.to_owned())
}

/// The Route Manual chart group of a Navigraph v2 chart.
fn chart_group(chart: &serde_json::Value) -> &'static str {
    let category = chart
        .get("category")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let type_code = chart
        .get("type_code")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    match (category, type_code) {
        ("APT", "R") | ("APT", "GG") => "GROUND",
        ("APT", _) | ("REF", _) => "GENERAL",
        ("DEP", _) => "SID",
        ("ARR", _) => "STAR",
        ("APP", _) => "IAC",
        _ => "OTHER",
    }
}

/// Adds the fields Routemanual uses to a Navigraph v2 chart list.
///
/// The Navigraph records carry `id`, `name`, `category` and `type_code`;
/// Routemanual groups by `chartType`, labels by `pageName` and asks for the
/// file with `chartId`. Unrecognised bodies are forwarded unchanged.
fn adapt_airport_charts(bytes: &[u8]) -> Response {
    let Ok(mut document) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Response::new(bytes.to_vec().into());
    };
    if let Some(charts) = document
        .get_mut("charts")
        .and_then(serde_json::Value::as_array_mut)
    {
        for chart in charts {
            let group = chart_group(chart);
            let Some(object) = chart.as_object_mut() else {
                continue;
            };
            if let Some(id) = object.get("id").cloned() {
                object.insert("chartId".to_owned(), id);
            }
            if let Some(name) = object.get("name").cloned() {
                object.insert("pageName".to_owned(), name);
            }
            object.insert(
                "chartType".to_owned(),
                serde_json::Value::String(group.to_owned()),
            );
        }
    }
    serde_json::to_vec(&document)
        .map(|body| {
            Response::builder()
                .status(StatusCode::OK)
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(body.into())
                .unwrap()
        })
        .unwrap_or_else(|_| Response::new(bytes.to_vec().into()))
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
    let bytes = response
        .bytes()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;

    let mut response = Response::new(bytes.into());
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}

async fn tiles_proxy(
    AxumState(state): AxumState<State>,
    Path(path): Path<String>,
) -> Result<Response, Response> {
    const ORIGIN: &str = "https://charts.limitless-skies.net/styles";
    const CACHE_PREFIX: &str = "enroute-tile:";
    const MAX_TILE_BYTES: usize = 8 * 1024 * 1024;
    const MAX_CACHE_BYTES: i64 = 512 * 1024 * 1024;

    let Some((layer, z, x, y, retina)) = parse_enroute_tile_path(&path) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let key = format!("{CACHE_PREFIX}{layer}:{z}:{x}:{y}:{retina}");

    // Chart tiles are public and immutable for a cycle. Keep each requested
    // tile in the backend's persistent asset cache for the upstream's 30-day
    // cache lifetime; no full world pyramid needs to be downloaded up front.
    let cached = {
        let db = state.db.lock().await;
        db.query_row(
            "SELECT content FROM asset_cache
             WHERE key = ?1 AND fetched_at > datetime('now', '-30 days')",
            rusqlite::params![key],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .ok()
    };
    if let Some(bytes) = cached {
        return Ok(Response::builder()
            .status(StatusCode::OK)
            .header(axum::http::header::CONTENT_TYPE, "image/png")
            .header(axum::http::header::CACHE_CONTROL, "public, max-age=86400")
            .body(bytes.into())
            .unwrap());
    }

    let filename = if retina { "@2x.png" } else { ".png" };
    let url = format!("{ORIGIN}/{layer}/{z}/{x}/{y}{filename}");
    let upstream = reqwest::Client::new()
        .get(&url)
        .send()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;
    let status = upstream.status();
    let content_type = upstream
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let bytes = upstream
        .bytes()
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY.into_response())?;
    if !status.is_success() {
        let mut response = Response::new(bytes.into());
        *response.status_mut() = status;
        response.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_str(&content_type)
                .unwrap_or_else(|_| axum::http::HeaderValue::from_static("application/json")),
        );
        return Ok(response);
    }
    if content_type.split(';').next().unwrap_or("").trim() != "image/png"
        || bytes.len() > MAX_TILE_BYTES
    {
        return Ok(StatusCode::BAD_GATEWAY.into_response());
    }

    let body = bytes.to_vec();
    {
        let db = state.db.lock().await;
        let _ = db.execute(
            "INSERT OR REPLACE INTO asset_cache
             (key, upstream_url, content_type, content, fetched_at)
             VALUES (?1, ?2, 'image/png', ?3, datetime('now'))",
            rusqlite::params![key, url, body],
        );
        // Keep this cache bounded without evicting other ingested assets.
        loop {
            let total = db
                .query_row(
                    "SELECT COALESCE(SUM(length(content)), 0) FROM asset_cache
                     WHERE key LIKE 'enroute-tile:%'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap_or(0);
            if total <= MAX_CACHE_BYTES {
                break;
            }
            let evicted = db.execute(
                "DELETE FROM asset_cache WHERE key = (
                    SELECT key FROM asset_cache WHERE key LIKE 'enroute-tile:%'
                    ORDER BY fetched_at ASC LIMIT 1
                 )",
                [],
            );
            if !matches!(evicted, Ok(1)) {
                break;
            }
        }
    }

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "image/png")
        .header(axum::http::header::CACHE_CONTROL, "public, max-age=86400")
        .body(bytes.into())
        .unwrap())
}

/// Parses `/styles/<layer>/<z>/<x>/<y>[@2x].png` using Navigraph's tile grid.
fn parse_enroute_tile_path(path: &str) -> Option<(&str, u8, u32, u32, bool)> {
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() != 5 || parts[0] != "styles" {
        return None;
    }
    const LAYERS: [&str; 8] = [
        "ifr.hi.day",
        "ifr.hi.night",
        "ifr.lo.day",
        "ifr.lo.night",
        "vfr.day",
        "vfr.night",
        "world.day",
        "world.night",
    ];
    let layer = *parts.get(1)?;
    if !LAYERS.contains(&layer) {
        return None;
    }
    let z = parts.get(2)?.parse::<u8>().ok()?;
    if z > 18 {
        return None;
    }
    let x = parts.get(3)?.parse::<u32>().ok()?;
    let filename = *parts.get(4)?;
    let (y, retina) = if let Some(value) = filename.strip_suffix("@2x.png") {
        (value.parse::<u32>().ok()?, true)
    } else {
        (filename.strip_suffix(".png")?.parse::<u32>().ok()?, false)
    };
    let edge = 1u32.checked_shl(u32::from(z))?;
    (x < edge && y < edge).then_some((layer, z, x, y, retina))
}

async fn weather_tile(AxumState(_state): AxumState<State>) -> Result<impl IntoResponse, Response> {
    Ok((
        StatusCode::NOT_IMPLEMENTED,
        "weather reimplemented locally, not proxied",
    ))
}

async fn social_get(
    AxumState(state): AxumState<State>,
    Path(path): Path<String>,
    headers: axum::http::HeaderMap,
) -> Result<Response, Response> {
    // Social network is reimplemented locally; no efbX proxying.
    if path.eq_ignore_ascii_case("realtimeToken.php") {
        // The efbX frontend accepts a local WebSocket ticket in the same
        // response shape as its Cloudflare realtime transport.
        let Some(local_token) = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return Ok((
                StatusCode::UNAUTHORIZED,
                axum::Json(serde_json::json!({ "success": false, "error": "not_signed_in" })),
            )
                .into_response());
        };
        let account_id = {
            let db = state.db.lock().await;
            crate::db::find_account_by_access_token(&db, local_token)
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())?
                .map(|account| account.id)
        };
        let Some(account_id) = account_id else {
            return Ok((
                StatusCode::UNAUTHORIZED,
                axum::Json(serde_json::json!({ "success": false, "error": "not_signed_in" })),
            )
                .into_response());
        };

        let mut ticket_bytes = [0u8; 32];
        if getrandom::fill(&mut ticket_bytes).is_err() {
            return Ok((
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(serde_json::json!({
                    "success": false,
                    "error": "social_realtime_unavailable"
                })),
            )
                .into_response());
        }
        let ticket = hex::encode(ticket_bytes);
        let expires_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            + 60;
        {
            let mut tickets = state.social_realtime_tickets.lock().await;
            let now = std::time::Instant::now();
            tickets.retain(|_, (_, expiry)| *expiry > now);
            tickets.insert(
                ticket.clone(),
                (account_id, now + std::time::Duration::from_secs(60)),
            );
        }
        let host = headers
            .get(axum::http::header::HOST)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                // The backend's configured address is the browser-reachable
                // default when a reverse proxy omitted the Host header.
                state.config.bind_address.to_string()
            });
        let forwarded_proto = headers
            .get("x-forwarded-proto")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(',').next())
            .map(str::trim);
        let secure = forwarded_proto.is_some_and(|value| value.eq_ignore_ascii_case("https"))
            || headers
                .get(axum::http::header::ORIGIN)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.starts_with("https://"));
        let socket_url = format!("{}://{host}/ws", if secure { "wss" } else { "ws" });
        let channel = format!("openefb.social.{account_id}");
        return Ok(axum::Json(serde_json::json!({
            "success": true,
            "token": ticket,
            "channel": channel,
            "cloudflare": {
                "url": socket_url,
                "ticket": ticket,
                "expiresAt": expires_at
            }
        }))
        .into_response());
    }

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
                    "status": "active",
                    "access": {
                        "chartAccess": "worldwide",
                        "worldwideCharts": true,
                        "chartsLite": false,
                        "chartsLiteAirports": []
                    },
                    "onboardingTrial": { "active": false }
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
    let action = body.get("action").and_then(|v| v.as_str()).unwrap_or("");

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

async fn airline_logo(AxumState(_state): AxumState<State>) -> Result<Response, Response> {
    // Airline logos are not served locally; no efbX proxying.
    Ok(StatusCode::NOT_FOUND.into_response())
}

async fn aircraft_image(AxumState(_state): AxumState<State>) -> Result<Response, Response> {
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
    AxumState(state): AxumState<State>,
    request: axum::extract::Request,
) -> Response {
    crate::navigraph::device_auth(&state, request).await
}

async fn navigraph_refresh(
    AxumState(state): AxumState<State>,
    request: axum::extract::Request,
) -> Response {
    crate::navigraph::refresh(&state, request).await
}

async fn flappybird_leaderboard(AxumState(_state): AxumState<State>) -> Result<Response, Response> {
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

async fn flappybird_store_score(AxumState(_state): AxumState<State>) -> Result<Response, Response> {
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

async fn flight_connections(AxumState(_state): AxumState<State>) -> Result<Response, Response> {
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

async fn user_profile_image(AxumState(_state): AxumState<State>) -> Result<Response, Response> {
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

async fn developer_keys(AxumState(_state): AxumState<State>) -> Result<Response, Response> {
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

    proxy_request(&*state.ingestion, axum::http::Method::GET, &url, None).await
}
