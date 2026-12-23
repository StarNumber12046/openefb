//! The game of the bird that flies of efbX.
//!
//! The original connector publishes the table of the scores of the game and
//! stores the score of the pilot in the backend of efbX. The port asks the
//! same services, so that the scores of the pilot are the same as the scores
//! of the original.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the table of the scores at
//! the line 27091 and the storage of the score at the line 30990.

use std::sync::RwLock;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::Value;

use super::AppState;

/// The timeout of one request to the service of the game.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The addresses of the services of the game.
///
/// The original asks the backend of efbX for the table of the scores and for
/// the storage of the score. The addresses are configurable, because the
/// services of efbX are to be replaced.
pub(crate) struct FlappybirdService {
    /// The address of the service of the table of the scores.
    leaderboard_origin: RwLock<Option<String>>,
    /// The address of the service that keeps the scores.
    score_origin: RwLock<Option<String>>,
}

impl FlappybirdService {
    /// Builds the service of the game.
    pub(crate) fn new() -> Self {
        Self {
            leaderboard_origin: RwLock::new(super::vendor::service_address(
                super::vendor::FLAPPYBIRD_VARIABLE,
                super::vendor::FLAPPYBIRD,
            )),
            score_origin: RwLock::new(super::vendor::service_address(
                super::vendor::FLAPPYBIRD_SCORE_VARIABLE,
                super::vendor::FLAPPYBIRD_SCORE,
            )),
        }
    }

    /// Selects the address of the service of the table of the scores.
    pub(crate) fn set_leaderboard_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.leaderboard_origin.write() {
            *configured = origin.map(|origin| super::vendor::folder_or(&origin));
        }
    }

    /// Selects the address of the service that keeps the scores.
    pub(crate) fn set_score_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.score_origin.write() {
            *configured = origin.map(|origin| super::vendor::folder_or(&origin));
        }
    }

    /// The address of the service of the table of the scores.
    fn leaderboard(&self) -> Option<String> {
        self.leaderboard_origin
            .read()
            .ok()
            .and_then(|origin| origin.clone())
    }

    /// The address of the service that keeps the scores.
    fn score(&self) -> Option<String> {
        self.score_origin
            .read()
            .ok()
            .and_then(|origin| origin.clone())
    }
}

/// Answers `GET /efbx/flappybird/leaderboard`.
///
/// The original asks the service of efbX for the table of the scores and
/// publishes the answer of the service unchanged.
pub(crate) async fn leaderboard(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/flappybird/leaderboard");
    }

    let account = query_parameter(request.uri().query().unwrap_or_default(), "userID")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    let account = if account.is_empty() {
        None
    } else {
        match account.parse::<i64>() {
            Ok(account) if account > 0 => Some(account),
            _ => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    serde_json::json!({
                        "success": false,
                        "error": "invalid_user_id",
                    }),
                );
            }
        }
    };

    let Some(origin) = state.flappybird.leaderboard() else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            serde_json::json!({
                "success": false,
                "error": "leaderboard_request_failed",
                "detail": "the service of the game is not configured",
            }),
        );
    };

    let mut url = format!("{origin}flappybirdLeaderboard.php");
    if let Some(account) = account {
        url.push_str(&format!(
            "?userID={account}&macEnt={}",
            super::escape_data_string(&state.device_identity_string())
        ));
    }

    let client = match reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build() {
        Ok(client) => client,
        Err(error) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                serde_json::json!({
                    "success": false,
                    "error": "leaderboard_request_failed",
                    "detail": error.to_string(),
                }),
            );
        }
    };
    let Ok(response) = client.get(url).send().await else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            serde_json::json!({
                "success": false,
                "error": "leaderboard_request_failed",
                "detail": "the service of the game could not be reached",
            }),
        );
    };
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    let mut answer = Response::new(Body::from(body));
    *answer.status_mut() = status;
    answer.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    answer.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    answer
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    answer
}

/// Answers `POST /efbx/flappybird/storescore`.
///
/// The original stores the score of the pilot in the backend of efbX and
/// answers that the score was stored.
pub(crate) async fn store_score(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/flappybird/storescore");
    }

    let bytes = match axum::body::to_bytes(request.into_body(), 64 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return text_response(
                StatusCode::BAD_REQUEST,
                "Missing or invalid userID or score",
            )
        }
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&bytes) else {
        return text_response(
            StatusCode::BAD_REQUEST,
            "Missing or invalid userID or score",
        );
    };
    let account = payload
        .get("userID")
        .map(integer_text)
        .and_then(|value| value.parse::<i64>().ok());
    let score = payload
        .get("score")
        .map(integer_text)
        .and_then(|value| value.parse::<i64>().ok());
    let (Some(account), Some(score)) = (account, score) else {
        return text_response(
            StatusCode::BAD_REQUEST,
            "Missing or invalid userID or score",
        );
    };

    let Some(origin) = state.flappybird.score() else {
        return text_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Flappy Bird score store failed: the service of the game is not configured",
        );
    };

    let client = match reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build() {
        Ok(client) => client,
        Err(error) => {
            return text_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Flappy Bird score store failed: {error}"),
            );
        }
    };
    let form = [
        ("userID", account.to_string()),
        ("score", score.to_string()),
        ("macEnt", state.device_identity_string()),
    ];
    let Ok(response) = client
        .post(format!("{origin}flappybirdStoreScore.php"))
        .form(&form)
        .send()
        .await
    else {
        return text_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Flappy Bird score store failed: the service of the game could not be reached",
        );
    };
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return text_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!(
                "Flappy Bird score store failed: Cloud Flappy Bird score update failed: {body}"
            ),
        );
    }
    json_response(StatusCode::OK, serde_json::json!({ "stored": true }))
}

/// The text of a number of a document of JSON.
///
/// The original reads the identifier of the account and the score as objects
/// and writes them as text, so that a number and a text of a number are the
/// same.
fn integer_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

/// Reads the value of a parameter of a query.
fn query_parameter(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return Some(super::percent_decode(value));
        }
    }
    None
}

/// A JSON response of the route.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// A text response of the route.
fn text_response(status: StatusCode, message: &str) -> Response {
    let mut response = Response::new(Body::from(message.to_owned()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}
