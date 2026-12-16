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
//! - `WebServer.cs:28653` — `ForwardCloudResponseAsync`, the answer of the
//!   backend.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// Answers `GET /efbx/social/presence` and `GET /efbx/social/presence-track`.
///
/// The original relays the presence of the pilot and the route of a pilot of
/// the social network to the backend of efbX.
pub(crate) async fn presence(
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
    let endpoint = match path.as_str() {
        "/efbx/social/presence" => "social/presence.php".to_owned(),
        "/efbx/social/presence-track" => {
            let Some(user_id) = positive_user_id(request.uri().query()) else {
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

/// The identifier of a pilot of the social network.
///
/// The original reads the identifier as a positive number and it refuses the
/// request when the identifier is not one.
fn positive_user_id(query: Option<&str>) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        if !name.eq_ignore_ascii_case("userId") {
            continue;
        }
        let value = value.trim();
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let parsed = value.parse::<i64>().ok()?;
        if parsed <= 0 {
            return None;
        }
        return Some(parsed.to_string());
    }
    None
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
    use super::positive_user_id;

    #[test]
    fn reads_the_identifier_of_the_pilot() {
        assert_eq!(positive_user_id(Some("userId=42")), Some("42".to_owned()));
        assert_eq!(
            positive_user_id(Some("other=1&userId=7")),
            Some("7".to_owned())
        );
    }

    #[test]
    fn refuses_an_identifier_that_is_not_a_positive_number() {
        assert_eq!(positive_user_id(None), None);
        assert_eq!(positive_user_id(Some("")), None);
        assert_eq!(positive_user_id(Some("userId=")), None);
        assert_eq!(positive_user_id(Some("userId=0")), None);
        assert_eq!(positive_user_id(Some("userId=-3")), None);
        assert_eq!(positive_user_id(Some("userId=3.5")), None);
        assert_eq!(positive_user_id(Some("userId=abc")), None);
        assert_eq!(positive_user_id(Some("other=3")), None);
    }
}
