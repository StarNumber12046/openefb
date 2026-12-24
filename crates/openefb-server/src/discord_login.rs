//! Discord OAuth2 sign-in in the Connector.
//!
//! The login page replaces the efbX sign-in and sign-up forms with a single
//! "Sign in with Discord" action. The cloud service owns the Discord OAuth
//! application and exchanges the authorization code; the Connector saves the
//! issued local tokens in `Settings.json` and restarts the shell so that the
//! restored session uses them.

use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::vatsim::save_session_token;
use super::vendor;
use super::AppState;

/// The HTML of the login page served while no account is signed in.
pub(crate) const LOGIN_PAGE: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>OpenEFB — Sign in</title>
<style>
  :root { color-scheme: dark; }
  * { box-sizing: border-box; }
  body {
    margin: 0; min-height: 100vh; display: grid; place-items: center;
    background: radial-gradient(circle at 50% 0%, #232a3b 0%, #12151d 62%);
    color: #e5fff6; font: 16px/1.5 system-ui, -apple-system, Segoe UI, sans-serif;
    padding: 24px;
  }
  main {
    width: min(420px, 100%); padding: 40px 36px; border-radius: 16px;
    background: #1a1f2b; border: 1px solid #2c3446;
    box-shadow: 0 24px 64px rgba(0, 0, 0, .45); text-align: center;
  }
  .mark {
    width: 56px; height: 56px; margin: 0 auto 18px; border-radius: 14px;
    background: #5865f2; display: grid; place-items: center;
    font-size: 30px; font-weight: 700; color: #fff;
  }
  h1 { margin: 0 0 8px; font-size: 24px; letter-spacing: -.02em; }
  p { margin: 0 0 28px; color: #a7b2c6; }
  a.button {
    display: inline-flex; align-items: center; justify-content: center; gap: 10px;
    width: 100%; padding: 14px 20px; border-radius: 8px;
    background: #5865f2; color: #fff; text-decoration: none;
    font-weight: 600; font-size: 16px;
  }
  a.button:hover { background: #4752c4; }
  a.button:focus-visible { outline: 2px solid #e5fff6; outline-offset: 2px; }
</style>
</head>
<body>
<main>
  <div class="mark" aria-hidden="true">D</div>
  <h1>OpenEFB</h1>
  <p>Sign in with your Discord account to access your flight bag.</p>
  <a class="button" href="/oauth/discord/login">Sign in with Discord</a>
</main>
</body>
</html>
"#;

/// Answers `GET /oauth/discord/login` by redirecting to the cloud service's
/// Discord authorization endpoint.
pub(crate) async fn login(method: Method) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let Some(origin) = vendor::cloud_origin() else {
        return html_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Discord sign-in unavailable",
            "OPENEFB_CLOUD_ORIGIN is not configured. Set it to the OpenEFB cloud service URL and restart OpenEFB.",
            false,
        );
    };
    redirect(format!(
        "{}/auth/discord/login",
        origin.trim_end_matches('/')
    ))
}

#[derive(Deserialize)]
struct DiscordCallbackResponse {
    access_token: String,
    refresh_token: Option<String>,
}

/// Answers `GET /oauth/discord/callback`, where Discord returns the code.
pub(crate) async fn callback(State(state): State<AppState>, method: Method, uri: Uri) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let query: std::collections::HashMap<String, String> =
        url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();

    if let Some(error) = query.get("error") {
        return html_response(
            StatusCode::BAD_REQUEST,
            "Discord sign-in failed",
            &format!("Discord did not complete authorization ({error})."),
            false,
        );
    }
    let (Some(code), Some(auth_state)) = (query.get("code"), query.get("state")) else {
        return html_response(
            StatusCode::BAD_REQUEST,
            "Discord sign-in failed",
            "The authorization response was incomplete.",
            false,
        );
    };

    let Some(origin) = vendor::cloud_origin() else {
        return html_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Discord sign-in unavailable",
            "OPENEFB_CLOUD_ORIGIN is not configured.",
            false,
        );
    };
    let url = format!("{}/auth/discord/callback", origin.trim_end_matches('/'));
    let response = match reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .expect("the OAuth callback HTTP client can be constructed")
        .post(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .json(&serde_json::json!({ "code": code, "state": auth_state }))
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(%error, %url, "failed to reach the OpenEFB cloud service");
            return html_response(
                StatusCode::BAD_GATEWAY,
                "Discord sign-in failed",
                "The OpenEFB cloud service could not be reached.",
                false,
            );
        }
    };

    let status = response.status();
    let body = match response.text().await {
        Ok(body) => body,
        Err(_) => {
            return html_response(
                StatusCode::BAD_GATEWAY,
                "Discord sign-in failed",
                "The OpenEFB cloud service did not answer.",
                false,
            );
        }
    };
    if !status.is_success() {
        let reason = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|value| {
                value
                    .get("error")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("the cloud service answered with HTTP {status}"));
        tracing::warn!(%reason, "Discord sign-in callback failed");
        let title = "Discord sign-in failed";
        let message = if reason == "not_in_required_discord_guild" {
            "OpenEFB sign-in is restricted to members of the required Discord server."
        } else {
            &reason
        };
        return html_response(StatusCode::BAD_GATEWAY, title, message, false);
    }
    let tokens = match serde_json::from_str::<DiscordCallbackResponse>(&body) {
        Ok(tokens) if !tokens.access_token.trim().is_empty() => tokens,
        _ => {
            return html_response(
                StatusCode::BAD_GATEWAY,
                "Discord sign-in failed",
                "The cloud service returned an invalid token response.",
                false,
            );
        }
    };

    if let Err(message) = save_session_token(
        &state,
        tokens.access_token.trim(),
        tokens.refresh_token.as_deref().map(str::trim),
        true,
    ) {
        return html_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Discord sign-in failed",
            message,
            false,
        );
    }

    state.gui.request_restart();
    html_response(
        StatusCode::OK,
        "Signed in with Discord",
        "Your session is ready. OpenEFB is restarting…",
        true,
    )
}

fn redirect(location: String) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::FOUND;
    response.headers_mut().insert(
        header::LOCATION,
        HeaderValue::from_str(&location).expect("the redirect URI is a valid header value"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn html_response(status: StatusCode, title: &str, message: &str, success: bool) -> Response {
    let color = if success { "#23a55a" } else { "#f23f43" };
    let action = if success {
        String::new()
    } else {
        "<p><a href=\"/oauth/discord/login\" style=\"color:#8ea1e1\">Try again</a></p>".to_owned()
    };
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>OpenEFB — {escape_title}</title></head>\
         <body style=\"background:#12151d;color:#e5fff6;font:16px system-ui;text-align:center;padding:12vh 24px\">\
         <h1 style=\"color:{color}\">{escape_title}</h1>\
         <p>{escape_message}</p>{action}</body></html>",
        escape_title = html_encode(title),
        escape_message = html_encode(message),
    );
    let mut response = (status, html).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn html_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => encoded.push_str("&amp;"),
            '<' => encoded.push_str("&lt;"),
            '>' => encoded.push_str("&gt;"),
            '"' => encoded.push_str("&quot;"),
            '\'' => encoded.push_str("&#39;"),
            _ => encoded.push(character),
        }
    }
    encoded
}
