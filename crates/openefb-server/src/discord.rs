//! The routes of the link of Discord.
//!
//! The original connector relays the routes of the link of Discord to the
//! backend of efbX, which drives the connection of the account with the
//! servers of Discord. It sends the access code of the account in the header
//! of the request and it forwards the state and the body of the answer of the
//! backend.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`:
//!
//! - `WebServer.cs:43303` — `HandleDiscordLinkProxyAsync`, the routes of the
//!   link.
//! - `WebServer.cs:43381` — `HandleDiscordScreenshotPostAsync`, the share of
//!   a screenshot in Discord.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use reqwest::Client;
use serde_json::{json, Value};
use tokio::sync::Semaphore;

use super::AppState;

/// The maximum size of the body of a request of the share of a screenshot.
const MAX_BODY_BYTES: usize = 16 * 1024;

/// The maximum size of a screenshot that the connector sends to Discord.
const MAX_SCREENSHOT_BYTES: u64 = 8 * 1024 * 1024;

/// The header that the frontend of Discord sends.
const UI_HEADER: &str = "x-efbx-discord-ui";

/// The clients of the services of Discord.
///
/// The original gives the link of Discord a timeout of twenty-five seconds and
/// the share of a screenshot a timeout of sixty-five seconds.
pub(crate) struct DiscordService {
    link: Client,
    screenshot: Client,
    origin: std::sync::RwLock<String>,
    screenshots_origin: std::sync::RwLock<String>,
    gate: Arc<Semaphore>,
}

impl DiscordService {
    /// Builds the clients of the services of Discord.
    ///
    /// The original names the addresses of the services of efbX in its own
    /// code, and the port keeps them, so that the port works against the
    /// services of efbX. The environment or the caller may replace every
    /// address, so that the port may work against another backend later.
    pub(crate) fn new() -> Self {
        let link = Client::builder()
            .timeout(std::time::Duration::from_secs(25))
            .build()
            .unwrap_or_default();
        let screenshot = Client::builder()
            .timeout(std::time::Duration::from_secs(65))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            link,
            screenshot,
            origin: std::sync::RwLock::new(
                super::vendor::service_address(
                    super::vendor::DISCORD_VARIABLE,
                    super::vendor::DISCORD,
                )
                .unwrap_or_default(),
            ),
            screenshots_origin: std::sync::RwLock::new(
                super::vendor::service_address(
                    super::vendor::DISCORD_SCREENSHOTS_VARIABLE,
                    super::vendor::DISCORD_SCREENSHOTS,
                )
                .unwrap_or_default(),
            ),
            gate: Arc::new(Semaphore::new(1)),
        }
    }

    /// The address of the service of the link of Discord.
    fn origin(&self) -> Option<String> {
        let origin = self
            .origin
            .read()
            .map(|origin| origin.clone())
            .unwrap_or_else(|_| super::vendor::DISCORD.to_owned());
        if origin.trim().is_empty() {
            None
        } else {
            Some(origin)
        }
    }

    /// The address of the service that receives the screenshots.
    fn screenshots_origin(&self) -> Option<String> {
        let origin = self
            .screenshots_origin
            .read()
            .map(|origin| origin.clone())
            .unwrap_or_else(|_| super::vendor::DISCORD_SCREENSHOTS.to_owned());
        if origin.trim().is_empty() {
            None
        } else {
            Some(origin)
        }
    }

    /// Replaces the address of the service of the link of Discord.
    pub(crate) fn set_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.origin.write() {
            *configured = origin
                .map(|value| {
                    if value.ends_with('/') {
                        value
                    } else {
                        format!("{value}/")
                    }
                })
                .unwrap_or_default();
        }
    }

    /// Replaces the address of the service that receives the screenshots.
    pub(crate) fn set_screenshots_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.screenshots_origin.write() {
            *configured = origin
                .map(|value| {
                    if value.ends_with('/') {
                        value
                    } else {
                        format!("{value}/")
                    }
                })
                .unwrap_or_default();
        }
    }
}

/// The routes of the link of Discord that answer a reading.
///
/// The original asks the backend for the state of the link and for the
/// destinations of the screenshots.
pub(crate) async fn link_get(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    let action = match request.uri().path() {
        "/efbx/discord/status" => "status",
        "/efbx/discord/screenshot-destinations" => "screenshotDestinations",
        _ => return unknown_endpoint(),
    };
    link(State(state), method, request, action).await
}

/// The routes of the link of Discord that change the link.
///
/// The original asks the backend to open Discord, to connect the account and
/// to disconnect the account.
pub(crate) async fn link_post(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    let action = match request.uri().path() {
        "/efbx/discord/open" => "openDiscordLaunch",
        "/efbx/discord/connect" => "connect",
        "/efbx/discord/disconnect" => "disconnect",
        _ => return unknown_endpoint(),
    };
    link(State(state), method, request, action).await
}

/// Relays a route of the link of Discord to the backend of efbX.
async fn link(
    State(state): State<AppState>,
    method: Method,
    request: Request,
    action: &str,
) -> Response {
    if !is_discord_ui(&request) {
        return error_response(
            StatusCode::FORBIDDEN,
            json!({ "success": false, "error": "Invalid Discord request" }),
        );
    }

    let Some(token) = state.root_access_code() else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "Not signed in" }),
        );
    };

    // The original reads the state of the link and the destinations of the
    // screenshots with a reading, and it changes the link with a write.
    let reading = matches!(action, "status" | "screenshotDestinations");
    let expected = if reading { Method::GET } else { Method::POST };
    if method != expected {
        return error_response(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({ "success": false, "error": "Method not allowed" }),
        );
    }

    let Some(origin) = state.discord.origin() else {
        return error_response(
            StatusCode::BAD_GATEWAY,
            json!({ "success": false, "error": "Discord cloud API unavailable" }),
        );
    };
    let mut url = format!("{origin}{action}.php");
    if action == "screenshotDestinations" {
        if let Some(guild) = query_value(request.uri().query(), "guild") {
            if !is_discord_guild(&guild) {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    json!({ "success": false, "error": "Invalid Discord server" }),
                );
            }
            url.push_str(&format!("?guild={guild}"));
        }
    }

    let mut outgoing = if reading {
        state.discord.link.get(&url)
    } else {
        state.discord.link.post(&url).body("{}")
    };
    outgoing = outgoing
        .bearer_auth(token)
        .header(header::ACCEPT, "application/json");
    if !reading {
        outgoing = outgoing.header(header::CONTENT_TYPE, "application/json");
    }

    match outgoing.send().await {
        Ok(response) => {
            let status = response.status();
            let body = response.bytes().await.unwrap_or_default();
            no_store(raw_response(
                status,
                body.to_vec(),
                "application/json; charset=utf-8",
            ))
        }
        Err(error) => {
            tracing::warn!(%error, "the service of Discord could not be reached");
            error_response(
                StatusCode::BAD_GATEWAY,
                json!({ "success": false, "error": "Discord cloud API unavailable" }),
            )
        }
    }
}

/// The routes that share a screenshot in Discord.
///
/// The original shares the screenshot with the destination that the body names,
/// with a channel that the body names, or with the list of the destinations
/// that the body names.
pub(crate) async fn screenshot_post(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    let (custom_destination, multiple_destinations) = match request.uri().path() {
        "/efbx/discord/post-screenshot" => (false, false),
        "/efbx/discord/post-to-server" => (true, false),
        "/efbx/discord/post-to-destinations" => (false, true),
        _ => return unknown_endpoint(),
    };

    if method != Method::POST || !is_discord_ui(&request) {
        return error_response(
            StatusCode::FORBIDDEN,
            json!({ "success": false, "error": "Invalid request" }),
        );
    }

    if request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .is_some_and(|length| length > MAX_BODY_BYTES as u64)
    {
        return error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "success": false, "error": "Request too large" }),
        );
    }

    if !is_same_authority(&request) {
        return error_response(
            StatusCode::FORBIDDEN,
            json!({ "success": false, "error": "Cross-origin sharing denied" }),
        );
    }

    let Some(token) = state.root_access_code() else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "Not signed in" }),
        );
    };

    // The original shares one screenshot at a time, so that the service of
    // Discord does not refuse the tickets of the connector.
    let Ok(permit) = state.discord.gate.try_acquire() else {
        return error_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "success": false, "error": "Another share is in progress" }),
        );
    };
    let _permit = permit;

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => {
            return error_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({ "success": false, "error": "Request too large" }),
            )
        }
    };
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(payload) => payload,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({ "success": false, "error": "Invalid request JSON" }),
            )
        }
    };

    let id = text_of(payload.get("id"));
    let caption = text_of(payload.get("caption")).trim().to_owned();
    let channel_id = text_of(payload.get("channelId"));
    let destinations = payload.get("destinations").and_then(Value::as_array);

    if multiple_destinations {
        let valid = destinations.is_some_and(|destinations| {
            (1..=3).contains(&destinations.len())
                && destinations.iter().all(|value| {
                    let text = value.as_str().unwrap_or_default();
                    text == "community" || is_discord_guild(text)
                })
                && unique(destinations)
        });
        if !valid {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "Choose between one and three valid Discord destinations"
                }),
            );
        }
    }

    if custom_destination && !is_discord_guild(&channel_id) {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "Choose a Discord channel" }),
        );
    }

    if !super::screenshots::safe_screenshot_id(&id)
        || id.len() > 160
        || caption.chars().count() > 400
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "Invalid screenshot or caption" }),
        );
    }

    let Some(root) = super::screenshots::screenshots_root(&state) else {
        return error_response(
            StatusCode::NOT_FOUND,
            json!({ "success": false, "error": "Screenshot not found" }),
        );
    };
    let Some(path) = super::screenshots::find_image(&root, &id) else {
        return error_response(
            StatusCode::NOT_FOUND,
            json!({ "success": false, "error": "Screenshot not found" }),
        );
    };
    let Ok(metadata) = std::fs::metadata(&path) else {
        return error_response(
            StatusCode::NOT_FOUND,
            json!({ "success": false, "error": "Screenshot not found" }),
        );
    };
    if metadata.len() == 0 || metadata.len() > MAX_SCREENSHOT_BYTES {
        return error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "success": false, "error": "Screenshot must be under 8 MB" }),
        );
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return error_response(
            StatusCode::BAD_GATEWAY,
            json!({ "success": false, "error": "Screenshot sharing is currently unavailable" }),
        );
    };
    let media_type = if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
    {
        "image/png"
    } else {
        "image/jpeg"
    };

    let mut ticket_body = json!({
        "caption": caption,
        "size": bytes.len(),
        "mime": media_type,
    });
    if custom_destination {
        ticket_body["channelId"] = json!(channel_id);
    }
    if multiple_destinations {
        ticket_body["destinations"] = json!(destinations.cloned().unwrap_or_default());
    }

    let Some(origin) = state.discord.origin() else {
        return error_response(
            StatusCode::BAD_GATEWAY,
            json!({ "success": false, "error": "Screenshot sharing is currently unavailable" }),
        );
    };
    let url = format!("{origin}prepareScreenshotPost.php");
    let prepared = state
        .discord
        .screenshot
        .post(&url)
        .bearer_auth(&token)
        .json(&ticket_body)
        .send()
        .await;
    let Ok(prepared) = prepared else {
        return error_response(
            StatusCode::BAD_GATEWAY,
            json!({ "success": false, "error": "Screenshot sharing is currently unavailable" }),
        );
    };
    let status = prepared.status();
    let text = prepared.text().await.unwrap_or_default();
    let document: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !status.is_success() || document.get("success").and_then(Value::as_bool) != Some(true) {
        let error = document
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Could not prepare Discord screenshot")
            .to_owned();
        let answer_status = if status.is_success() {
            StatusCode::BAD_GATEWAY
        } else {
            status
        };
        return error_response(answer_status, json!({ "success": false, "error": error }));
    }

    let mut results = document
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let ticket = document
        .get("ticket")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    if !ticket.is_empty() {
        let Some(screenshots_origin) = state.discord.screenshots_origin() else {
            return error_response(
                StatusCode::BAD_GATEWAY,
                json!({ "success": false, "error": "Screenshot sharing is currently unavailable" }),
            );
        };
        let reserved = state
            .discord
            .screenshot
            .post(format!("{screenshots_origin}reserve"))
            .bearer_auth(&ticket)
            .send()
            .await;
        let Ok(reserved) = reserved else {
            return error_response(
                StatusCode::BAD_GATEWAY,
                json!({ "success": false, "error": "Screenshot sharing is currently unavailable" }),
            );
        };
        if reserved.status() != StatusCode::NO_CONTENT {
            let status = reserved.status();
            let body = reserved.bytes().await.unwrap_or_default();
            return raw_response(status, body.to_vec(), "application/json; charset=utf-8");
        }

        let delivered = state
            .discord
            .screenshot
            .post(format!("{screenshots_origin}upload"))
            .bearer_auth(&ticket)
            .header(header::CONTENT_TYPE, media_type)
            .body(bytes)
            .send()
            .await;
        let Ok(delivered) = delivered else {
            return error_response(
                StatusCode::BAD_GATEWAY,
                json!({ "success": false, "error": "Screenshot sharing is currently unavailable" }),
            );
        };
        let status = delivered.status();
        let body = delivered.bytes().await.unwrap_or_default();
        let document: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let Some(deliveries) = document.get("results").and_then(Value::as_array) else {
            let answer_status = if status.is_success() {
                StatusCode::BAD_GATEWAY
            } else {
                status
            };
            return raw_response(
                answer_status,
                body.to_vec(),
                "application/json; charset=utf-8",
            );
        };
        for delivery in deliveries {
            results.push(delivery.clone());
        }
    }

    if multiple_destinations {
        return error_response(
            StatusCode::OK,
            json!({ "success": true, "results": results }),
        );
    }

    let single = results
        .first()
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(
            || json!({ "success": false, "error": "Discord did not confirm delivery" }),
        );
    let success = single.get("success").and_then(Value::as_bool) == Some(true);
    let answer_status = if success {
        StatusCode::OK
    } else {
        StatusCode::BAD_GATEWAY
    };
    error_response(answer_status, single)
}

/// Whether the request comes from the frontend of Discord.
fn is_discord_ui(request: &Request) -> bool {
    request
        .headers()
        .get(UI_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == "1")
}

/// Whether the identifier of a server of Discord is valid.
///
/// The original accepts the snowflake of Discord, that is a number of fifteen
/// to twenty-five digits.
fn is_discord_guild(value: &str) -> bool {
    (15..=25).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether the destinations of the share are different from each other.
fn unique(destinations: &[Value]) -> bool {
    let mut names: Vec<&str> = destinations
        .iter()
        .map(|value| value.as_str().unwrap_or_default())
        .collect();
    names.sort_unstable();
    names.windows(2).all(|pair| pair[0] != pair[1])
}

/// Whether the origin of the request is the connector itself.
fn is_same_authority(request: &Request) -> bool {
    let Some(origin) = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        // The original refuses a request that names another origin, and it
        // accepts a request that names no origin at all.
        return true;
    };
    let Ok(source) = url::Url::parse(origin) else {
        return false;
    };
    let authority = request
        .uri()
        .authority()
        .map(|authority| authority.as_str())
        .or_else(|| {
            request
                .headers()
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
        });
    let Some(authority) = authority else {
        return false;
    };
    let Ok(target) = url::Url::parse(&format!("http://{authority}")) else {
        return false;
    };
    source.host_str().is_some_and(|host| {
        target
            .host_str()
            .is_some_and(|target_host| host.eq_ignore_ascii_case(target_host))
    }) && source.port_or_known_default() == target.port_or_known_default()
}

/// The value of a parameter of the query.
fn query_value(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value.trim().to_owned());
        }
    }
    None
}

/// The text of a value of the body of a request.
fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(value) => value.to_string(),
    }
}

/// A route that the original does not know.
fn unknown_endpoint() -> Response {
    error_response(
        StatusCode::NOT_FOUND,
        json!({ "success": false, "error": "unknown_discord_endpoint" }),
    )
}

/// An answer with an error message.
fn error_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    no_store(raw_response(status, body, "application/json"))
}

/// A response that forwards the body of the backend.
fn raw_response(status: StatusCode, body: Vec<u8>, content_type: &str) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    if let Ok(value) = HeaderValue::from_str(content_type) {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response
}

/// Marks a response of the routes of Discord as private.
///
/// The original sets the header before it writes the body, so every answer
/// of the routes carries it.
fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::{is_discord_guild, unique};
    use serde_json::json;

    #[test]
    fn accepts_the_snowflakes_of_discord() {
        assert!(is_discord_guild("123456789012345"));
        assert!(is_discord_guild("1234567890123456789012345"));
        assert!(!is_discord_guild("12345678901234"));
        assert!(!is_discord_guild("12345678901234567890123456"));
        assert!(!is_discord_guild("12345678901234a"));
        assert!(!is_discord_guild(""));
    }

    #[test]
    fn refuses_the_destinations_that_repeat_themselves() {
        assert!(unique(&[json!("community"), json!("123456789012345")]));
        assert!(!unique(&[json!("community"), json!("community")]));
    }
}
