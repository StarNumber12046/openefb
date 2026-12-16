//! The routes of the social network of efbX.
//!
//! The original connector relays the routes of the social network to the
//! backend of efbX. It sends the access code of the account in the header of
//! the request and it forwards the answer of the backend, with its state and
//! its content type.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`:
//!
//! - `WebServer.cs:43631` — `CreateSocialApiRequest`, the request and its
//!   headers.
//! - `WebServer.cs:43641` — `HandleSocialGetRequestAsync`, the routes of the
//!   social network.
//! - `WebServer.cs:43766` — `HandleSocialPostRequestAsync`, the routes that
//!   change the social network.
//! - `WebServer.cs:28653` — `ForwardCloudResponseAsync`, the answer of the
//!   backend.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// Answers the routes `GET` of the social network of efbX.
///
/// The original relays the friends, the requests, the blocked pilots, the
/// search of a pilot, the privacy, the summary, the token of the presence in
/// real time, the presence, the route of a pilot and the shares of the
/// screenshots to the backend of efbX.
pub(crate) async fn get(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint(request.uri().path());
    }

    let Some(token) = state.social_access_token() else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            json!({
                "success": false,
                "error": "not_signed_in",
            }),
        );
    };

    let Some(origin) = state.origin_proxy().social() else {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "success": false,
                "error": "social_api_unavailable",
            }),
        );
    };

    let path = request.uri().path().to_ascii_lowercase();
    let query = request.uri().query().unwrap_or_default();
    let endpoint = match path.as_str() {
        "/efbx/social/friends" => "social/friends.php".to_owned(),
        "/efbx/social/requests" => "social/requests.php".to_owned(),
        "/efbx/social/blocked" => "social/blocked.php".to_owned(),
        "/efbx/social/privacy" => "social/privacy.php".to_owned(),
        "/efbx/social/summary" => "social/summary.php".to_owned(),
        "/efbx/social/realtime-token" => "social/realtimeToken.php".to_owned(),
        "/efbx/social/presence" => "social/presence.php".to_owned(),
        "/efbx/social/shared-screenshots" => {
            if query_parameter(query, "includeOwn").as_deref() == Some("1") {
                "social/sharedScreenshots.php?includeOwn=1".to_owned()
            } else {
                "social/sharedScreenshots.php".to_owned()
            }
        }
        "/efbx/social/own-screenshot-shares" => "social/sharedScreenshots.php?ownOnly=1".to_owned(),
        "/efbx/social/shared-screenshot-url" => {
            let Some(identifier) = positive_number(query, "id") else {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_shared_screenshot",
                    }),
                );
            };
            format!("social/sharedScreenshotUrl.php?id={identifier}")
        }
        "/efbx/social/presence-track" => {
            let Some(user_id) = positive_number(query, "userId") else {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_user",
                    }),
                );
            };
            format!("social/presenceTrack.php?userId={user_id}")
        }
        "/efbx/social/search" => {
            let Some(text) = search_text(query) else {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_search",
                        "message": "Search text must be between 2 and 64 characters.",
                    }),
                );
            };
            format!("social/search.php?q={}", encode(&text))
        }
        _ => {
            return error_response(
                StatusCode::NOT_FOUND,
                json!({
                    "success": false,
                    "error": "unknown_social_endpoint",
                }),
            )
        }
    };

    let url = format!("{origin}{endpoint}");
    let response = state
        .origin_proxy()
        .client()
        .get(&url)
        .bearer_auth(token)
        .header(header::ORIGIN, state.local_origin.clone())
        .header(header::ACCEPT, "application/json")
        .send()
        .await;

    match response {
        Ok(response) => forward(response).await,
        Err(error) if error.is_timeout() => error_response(
            StatusCode::GATEWAY_TIMEOUT,
            json!({
                "success": false,
                "error": "social_api_timeout",
            }),
        ),
        Err(error) => {
            tracing::warn!(%error, "the social service of efbX could not be reached");
            error_response(
                StatusCode::BAD_GATEWAY,
                json!({
                    "success": false,
                    "error": "social_api_unavailable",
                }),
            )
        }
    }
}

/// Answers the routes `POST` of the social network of efbX.
///
/// The original sends the request of the pilot to the backend of efbX, after
/// it removed the fields that name the pilot that acts.
pub(crate) async fn post(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint(request.uri().path());
    }

    let Some(token) = state.social_access_token() else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            json!({
                "success": false,
                "error": "not_signed_in",
            }),
        );
    };

    let Some(origin) = state.origin_proxy().social() else {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "success": false,
                "error": "social_api_unavailable",
            }),
        );
    };

    let path = request.uri().path().to_ascii_lowercase();
    let endpoint = match path.as_str() {
        "/efbx/social/request" => "social/sendRequest.php",
        "/efbx/social/respond" => "social/respondRequest.php",
        "/efbx/social/remove" => "social/removeFriend.php",
        "/efbx/social/block" => "social/blockUser.php",
        "/efbx/social/unblock" => "social/unblockUser.php",
        "/efbx/social/privacy" => "social/privacy.php",
        "/efbx/social/revoke-screenshot" => "social/revokeScreenshotShare.php",
        _ => {
            return error_response(
                StatusCode::NOT_FOUND,
                json!({
                    "success": false,
                    "error": "unknown_social_endpoint",
                }),
            )
        }
    };

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                }),
            )
        }
    };

    // The original removes the fields that name the pilot that acts, so that
    // the backend of efbX trusts the access code of the account.
    let mut payload = if body.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str::<Value>(&body) {
            Ok(value) => value,
            Err(_) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_json",
                    }),
                )
            }
        }
    };
    if let Some(object) = payload.as_object_mut() {
        for name in ["userID", "userId", "actingUserID", "actingUserId"] {
            object.remove(name);
        }
    }

    let url = format!("{origin}{endpoint}");
    let response = state
        .origin_proxy()
        .client()
        .post(&url)
        .bearer_auth(token)
        .header(header::ORIGIN, state.local_origin.clone())
        .header(header::ACCEPT, "application/json")
        .json(&payload)
        .send()
        .await;

    match response {
        Ok(response) => forward(response).await,
        Err(error) if error.is_timeout() => error_response(
            StatusCode::GATEWAY_TIMEOUT,
            json!({
                "success": false,
                "error": "social_api_timeout",
            }),
        ),
        Err(error) => {
            tracing::warn!(%error, "the social service of efbX could not be reached");
            error_response(
                StatusCode::BAD_GATEWAY,
                json!({
                    "success": false,
                    "error": "social_api_unavailable",
                }),
            )
        }
    }
}

/// Reads the body of a request.
async fn read_body(request: Request) -> Result<String, ()> {
    let bytes = axum::body::to_bytes(request.into_body(), 1024 * 1024)
        .await
        .map_err(|_| ())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The value of a parameter of the query.
///
/// The original reads the query of the request with the parser of the
/// framework, which reads the escapes of the value, so that the port reads
/// them too.
fn query_parameter(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(decode(value.trim()));
        }
    }
    None
}

/// Reads the escapes of a value of the query.
///
/// The original reads a plus sign as a space and reads the escapes of the
/// form `%xx` as the byte that they name.
fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let escape = &value[index + 1..index + 3];
                match u8::from_str_radix(escape, 16) {
                    Ok(byte) => {
                        decoded.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        decoded.push(b'%');
                        index += 1;
                    }
                }
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The positive number of a parameter of the query.
///
/// The original reads the number as a positive number and it refuses the
/// request when the parameter is not one.
fn positive_number(query: &str, name: &str) -> Option<String> {
    let value = query_parameter(query, name)?;
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let parsed = value.parse::<i64>().ok()?;
    if parsed <= 0 {
        return None;
    }
    Some(parsed.to_string())
}

/// The text of the search of a pilot.
///
/// The original accepts a text of two to sixty-four characters.
fn search_text(query: &str) -> Option<String> {
    let text = query_parameter(query, "q")?;
    let text = text.trim();
    if text.len() < 2 || text.len() > 64 {
        return None;
    }
    Some(text.to_owned())
}

/// The text of a parameter of the query, escaped for the address.
fn encode(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// Forwards the answer of the backend of the social network.
///
/// The original copies the state, the content type and the body of the
/// answer of the backend into the answer of the route.
async fn forward(response: reqwest::Response) -> Response {
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .unwrap_or_else(|| "application/json; charset=utf-8".to_owned());
    let body = match response.bytes().await {
        Ok(body) => body,
        Err(_) => {
            return error_response(
                StatusCode::BAD_GATEWAY,
                json!({
                    "success": false,
                    "error": "social_api_unavailable",
                }),
            )
        }
    };

    let mut answer = Response::new(Body::from(body));
    *answer.status_mut() = status;
    if let Ok(value) = HeaderValue::from_str(&content_type) {
        answer.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    answer
}

/// An answer with an error message.
fn error_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::{positive_number, query_parameter, search_text};

    #[test]
    fn reads_the_identifier_of_the_pilot() {
        assert_eq!(
            positive_number("userId=42", "userId"),
            Some("42".to_owned())
        );
        assert_eq!(
            positive_number("other=1&userId=7", "userId"),
            Some("7".to_owned())
        );
    }

    #[test]
    fn refuses_an_identifier_that_is_not_a_positive_number() {
        assert_eq!(positive_number("", "userId"), None);
        assert_eq!(positive_number("userId=", "userId"), None);
        assert_eq!(positive_number("userId=0", "userId"), None);
        assert_eq!(positive_number("userId=-3", "userId"), None);
        assert_eq!(positive_number("userId=3.5", "userId"), None);
        assert_eq!(positive_number("userId=abc", "userId"), None);
        assert_eq!(positive_number("other=3", "userId"), None);
    }

    #[test]
    fn reads_the_text_of_the_search() {
        assert_eq!(search_text("q=dl"), Some("dl".to_owned()));
        assert_eq!(search_text("q=%20dl%20"), Some("dl".to_owned()));
        assert_eq!(search_text("q=d"), None);
        assert_eq!(search_text("q="), None);
    }

    #[test]
    fn reads_the_parameter_of_the_query() {
        assert_eq!(
            query_parameter("includeOwn=1", "includeOwn"),
            Some("1".to_owned())
        );
        assert_eq!(
            query_parameter("includeOwn=0", "includeOwn"),
            Some("0".to_owned())
        );
        assert_eq!(query_parameter("", "includeOwn"), None);
    }
}
