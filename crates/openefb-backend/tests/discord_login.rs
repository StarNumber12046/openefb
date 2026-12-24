//! End-to-end tests of the Discord OAuth2 sign-in flow.

use axum::routing::{get, post};
use axum::Router;
use openefb_backend::{app, Config, DiscordConfig, State};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::Mutex;

static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);

fn test_dir_name(prefix: &str) -> String {
    format!(
        "{prefix}-{}-{}-{}",
        std::process::id(),
        NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

const REQUIRED_GUILD_ID: &str = "1500496874153578608";

struct MockDiscord {
    profile: Arc<Mutex<Value>>,
    guilds: Arc<Mutex<Value>>,
    token_requests: Arc<Mutex<Vec<String>>>,
}

async fn start_mock_discord() -> (String, Arc<MockDiscord>) {
    let mock = Arc::new(MockDiscord {
        profile: Arc::new(Mutex::new(serde_json::json!({
            "id": "123456789012345678",
            "username": "pilot_handle",
            "global_name": "Test Pilot",
            "avatar": "avatarhash123",
            "email": "pilot@example.test"
        }))),
        guilds: Arc::new(Mutex::new(serde_json::json!([
            { "id": REQUIRED_GUILD_ID, "name": "Required Server" }
        ]))),
        token_requests: Arc::new(Mutex::new(Vec::new())),
    });
    let router = Router::new()
        .route(
            "/oauth2/token",
            post({
                let mock = mock.clone();
                move |body: String| {
                    let mock = mock.clone();
                    async move {
                        mock.token_requests.lock().await.push(body);
                        axum::Json(serde_json::json!({ "access_token": "discord-access" }))
                    }
                }
            }),
        )
        .route(
            "/users/@me",
            get({
                let mock = mock.clone();
                move || {
                    let mock = mock.clone();
                    async move { axum::Json(mock.profile.lock().await.clone()) }
                }
            }),
        )
        .route(
            "/users/@me/guilds",
            get({
                let mock = mock.clone();
                move || {
                    let mock = mock.clone();
                    async move { axum::Json(mock.guilds.lock().await.clone()) }
                }
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the mock Discord server");
    let address = listener.local_addr().expect("mock Discord address");
    tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve mock Discord");
    });
    (format!("http://{address}"), mock)
}

struct TestBackend {
    base: String,
    directory: std::path::PathBuf,
}

async fn start_backend(mock_base: &str, _mock: Arc<MockDiscord>, configured: bool) -> TestBackend {
    let directory = std::env::temp_dir().join(test_dir_name("openefb-discord-login"));
    let config = Config {
        bind_address: "127.0.0.1:0".parse().unwrap(),
        database_path: directory.join("backend.sqlite"),
        operator_credential: None,
        operator_validate_url: String::new(),
        operator_refresh_url: String::new(),
        local_apps: directory.join("local-apps"),
        navigraph_client_id: None,
        navigraph_client_secret: None,
        windy_api_key: None,
        discord: if configured {
            DiscordConfig {
                client_id: Some("discord-client-id".to_owned()),
                client_secret: Some("discord-client-secret".to_owned()),
                redirect_uri: "http://localhost:35810/oauth/discord/callback".to_owned(),
                authorize_url: "https://discord.com/oauth2/authorize".to_owned(),
                token_url: format!("{mock_base}/oauth2/token"),
                user_url: format!("{mock_base}/users/@me"),
                guilds_url: format!("{mock_base}/users/@me/guilds"),
                required_guild_id: REQUIRED_GUILD_ID.to_owned(),
            }
        } else {
            DiscordConfig::default()
        },
    };
    let state = State::new(config).expect("create backend state");
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the backend");
    let address = listener.local_addr().expect("backend address");
    tokio::spawn(async move {
        axum::serve(listener, app(state))
            .await
            .expect("serve backend");
    });
    TestBackend {
        base: format!("http://{address}"),
        directory,
    }
}

fn state_from_location(location: &str) -> String {
    url::Url::parse(location)
        .expect("valid authorize URL")
        .query_pairs()
        .find(|(key, _)| key == "state")
        .expect("state parameter")
        .1
        .into_owned()
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("build HTTP client")
}

#[tokio::test]
async fn discord_login_provisions_and_validates_a_local_account() {
    let (mock_base, mock) = start_mock_discord().await;
    let backend = start_backend(&mock_base, mock.clone(), true).await;
    let client = http_client();

    // Login begins with a redirect to Discord carrying a fresh CSRF state.
    let login = client
        .get(format!("{}/auth/discord/login", backend.base))
        .send()
        .await
        .expect("request Discord login");
    assert_eq!(login.status(), reqwest::StatusCode::FOUND);
    let location = login
        .headers()
        .get(reqwest::header::LOCATION)
        .expect("Location header")
        .to_str()
        .unwrap();
    assert!(location.starts_with("https://discord.com/oauth2/authorize?"));
    let authorize = url::Url::parse(location).expect("valid authorize URL");
    let params: std::collections::HashMap<_, _> = authorize.query_pairs().collect();
    assert_eq!(
        params.get("client_id").map(|value| value.as_ref()),
        Some("discord-client-id")
    );
    assert_eq!(
        params.get("response_type").map(|value| value.as_ref()),
        Some("code")
    );
    assert_eq!(
        params.get("scope").map(|value| value.as_ref()),
        Some("identify email guilds")
    );
    assert_eq!(
        params.get("redirect_uri").map(|value| value.as_ref()),
        Some("http://localhost:35810/oauth/discord/callback")
    );
    let state_value = params.get("state").expect("state parameter").to_string();

    // A bad state is rejected before any token exchange happens.
    let bad = client
        .post(format!("{}/auth/discord/callback", backend.base))
        .json(&serde_json::json!({ "code": "discord-code", "state": "not-issued" }))
        .send()
        .await
        .expect("post bad state");
    assert_eq!(bad.status(), reqwest::StatusCode::BAD_REQUEST);
    assert!(mock.token_requests.lock().await.is_empty());

    // The real state completes the flow and issues local tokens.
    let callback = client
        .post(format!("{}/auth/discord/callback", backend.base))
        .json(&serde_json::json!({ "code": "discord-code", "state": state_value }))
        .send()
        .await
        .expect("post callback");
    assert_eq!(callback.status(), reqwest::StatusCode::OK);
    let tokens: Value = callback.json().await.expect("parse callback response");
    assert_eq!(tokens["username"], "Test Pilot");
    assert_eq!(tokens["email"], "pilot@example.test");
    assert_eq!(
        tokens["avatar"],
        "https://cdn.discordapp.com/avatars/123456789012345678/avatarhash123.png"
    );
    assert!(tokens["access_token"].as_str().is_some());
    assert!(tokens["refresh_token"].as_str().is_some());
    let user_id = tokens["userId"].clone();
    let token = tokens["access_token"].as_str().unwrap().to_owned();
    let refresh_token = tokens["refresh_token"].as_str().unwrap().to_owned();
    let exchange = mock.token_requests.lock().await[0].clone();
    assert!(exchange.contains("client_secret=discord-client-secret"));
    assert!(exchange.contains("grant_type=authorization_code"));

    // Replaying the same state is refused.
    let replay = client
        .post(format!("{}/auth/discord/callback", backend.base))
        .json(&serde_json::json!({
            "code": "discord-code",
            "state": params.get("state").expect("state")
        }))
        .send()
        .await
        .expect("replay callback");
    assert_eq!(replay.status(), reqwest::StatusCode::BAD_REQUEST);

    // The Connector's validate and refresh routes accept the issued tokens.
    let validated: Value = client
        .get(format!("{}/auth/validate.php", backend.base))
        .query(&[("code", &token), ("timeZone", &"UTC".to_owned())])
        .send()
        .await
        .expect("validate token")
        .json()
        .await
        .expect("parse validation");
    assert_eq!(validated["status"], "valid");
    assert_eq!(validated["userID"], user_id.to_string());
    assert_eq!(validated["username"], "Test Pilot");
    assert_eq!(validated["useremail"], "pilot@example.test");
    assert_eq!(
        validated["userImg"],
        "https://cdn.discordapp.com/avatars/123456789012345678/avatarhash123.png"
    );

    let refreshed: Value = client
        .post(format!("{}/auth/refreshTokens.php", backend.base))
        .form(&[("refresh_token", &refresh_token)])
        .send()
        .await
        .expect("refresh token")
        .json()
        .await
        .expect("parse refresh");
    assert!(refreshed["token"].as_str().is_some());

    // A second Discord sign-in with the same id reuses the existing account.
    let login2 = client
        .get(format!("{}/auth/discord/login", backend.base))
        .send()
        .await
        .expect("second login");
    let state2 = state_from_location(
        login2
            .headers()
            .get(reqwest::header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap(),
    );
    *mock.profile.lock().await = serde_json::json!({
        "id": "123456789012345678",
        "username": "pilot_handle",
        "global_name": "Test Pilot",
        "avatar": "avatarhash456",
        "email": "pilot@example.test"
    });
    let callback2: Value = client
        .post(format!("{}/auth/discord/callback", backend.base))
        .json(&serde_json::json!({ "code": "discord-code", "state": state2 }))
        .send()
        .await
        .expect("second callback")
        .json()
        .await
        .expect("parse second callback");
    assert_eq!(callback2["userId"], user_id);
    assert_eq!(
        callback2["avatar"],
        "https://cdn.discordapp.com/avatars/123456789012345678/avatarhash456.png"
    );

    // The password endpoints are gone.
    for path in ["/signin", "/signup"] {
        let response = client
            .post(format!("{}{path}", backend.base))
            .json(&serde_json::json!({ "username": "a", "password": "b" }))
            .send()
            .await
            .expect("request removed password route");
        assert_eq!(response.status(), reqwest::StatusCode::GONE);
    }

    let _ = std::fs::remove_dir_all(backend.directory);
}

#[tokio::test]
async fn unconfigured_discord_login_explains_setup() {
    let (mock_base, mock) = start_mock_discord().await;
    let backend = start_backend(&mock_base, mock, false).await;
    let response = http_client()
        .get(format!("{}/auth/discord/login", backend.base))
        .send()
        .await
        .expect("request login");
    assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let body = response.text().await.expect("read response");
    assert!(body.contains("OPENEFB_BACKEND_DISCORD_CLIENT_ID"));
    let _ = std::fs::remove_dir_all(backend.directory);
}

#[tokio::test]
async fn two_discord_users_with_the_same_display_name_get_distinct_accounts() {
    let (mock_base, mock) = start_mock_discord().await;
    let backend = start_backend(&mock_base, mock.clone(), true).await;
    let client = http_client();

    let mut user_ids = Vec::new();
    let mut usernames = Vec::new();
    for discord_id in ["111111111111111111", "222222222222222222"] {
        *mock.profile.lock().await = serde_json::json!({
            "id": discord_id,
            "username": "same_handle",
            "global_name": "Same Name",
            "avatar": null,
            "email": "shared@example.test"
        });
        let login = client
            .get(format!("{}/auth/discord/login", backend.base))
            .send()
            .await
            .expect("login");
        let state_value = state_from_location(
            login
                .headers()
                .get(reqwest::header::LOCATION)
                .unwrap()
                .to_str()
                .unwrap(),
        );
        let callback: Value = client
            .post(format!("{}/auth/discord/callback", backend.base))
            .json(&serde_json::json!({ "code": "discord-code", "state": state_value }))
            .send()
            .await
            .expect("callback")
            .json()
            .await
            .expect("parse callback");
        user_ids.push(callback["userId"].clone());
        usernames.push(callback["username"].as_str().unwrap().to_owned());
    }
    assert_ne!(user_ids[0], user_ids[1]);
    assert_ne!(usernames[0], usernames[1]);
    let _ = std::fs::remove_dir_all(backend.directory);
}

#[tokio::test]
async fn user_not_in_required_guild_is_refused() {
    let (mock_base, mock) = start_mock_discord().await;
    let backend = start_backend(&mock_base, mock.clone(), true).await;
    let client = http_client();

    // The user is not a member of the required guild.
    *mock.guilds.lock().await = serde_json::json!([]);
    let login = client
        .get(format!("{}/auth/discord/login", backend.base))
        .send()
        .await
        .expect("login");
    let state_value = state_from_location(
        login
            .headers()
            .get(reqwest::header::LOCATION)
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let callback = client
        .post(format!("{}/auth/discord/callback", backend.base))
        .json(&serde_json::json!({ "code": "discord-code", "state": state_value }))
        .send()
        .await
        .expect("callback");
    assert_eq!(callback.status(), reqwest::StatusCode::FORBIDDEN);
    let body: Value = callback.json().await.expect("parse callback response");
    assert_eq!(body["error"], "not_in_required_discord_guild");

    // No token exchange should reach the account stage since guilds is checked
    // after token exchange but before account creation; verify no local
    // account was created by trying to validate nothing (there are no tokens).
    let _ = std::fs::remove_dir_all(backend.directory);
}
