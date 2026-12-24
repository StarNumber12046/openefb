//! Discord OAuth2 sign-in for the OpenEFB cloud service.
//!
//! This replaces password-based sign-in and sign-up. Discord is the sole
//! identity provider: a successful authorization creates a local account on
//! first sign-in and issues the same access/refresh token pair that the
//! Connector validates through `/auth/validate.php`.

use crate::auth::issue_tokens;
use crate::State;
use axum::extract::State as AxumState;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use url::Url;

/// How long an authorization state remains valid.
const STATE_TTL: Duration = Duration::from_secs(10 * 60);

/// Scope requested from Discord. `identify` provisions the account, `email`
/// reads the account email when granted, and `guilds` is required to verify
/// that the pilot belongs to the required server.
const DISCORD_SCOPE: &str = "identify email guilds";

/// The Discord server whose members may sign in and create accounts.
pub const REQUIRED_GUILD_ID: &str = "1500496874153578608";

/// The configuration of the Discord OAuth application.
#[derive(Debug, Clone)]
pub struct DiscordConfig {
    /// The client id of the Discord application.
    pub client_id: Option<String>,
    /// The client secret of the Discord application.
    pub client_secret: Option<String>,
    /// The registered redirect URI, pointing at the Connector's callback.
    pub redirect_uri: String,
    /// The Discord authorization endpoint.
    pub authorize_url: String,
    /// The Discord token exchange endpoint.
    pub token_url: String,
    /// The Discord current-user endpoint.
    pub user_url: String,
    /// The Discord current-user guilds endpoint.
    pub guilds_url: String,
    /// The guild id whose members may sign in.
    pub required_guild_id: String,
}

impl Default for DiscordConfig {
    fn default() -> Self {
        Self {
            client_id: None,
            client_secret: None,
            redirect_uri: "http://localhost:35810/oauth/discord/callback".to_owned(),
            authorize_url: "https://discord.com/oauth2/authorize".to_owned(),
            token_url: "https://discord.com/api/oauth2/token".to_owned(),
            user_url: "https://discord.com/api/users/@me".to_owned(),
            guilds_url: "https://discord.com/api/users/@me/guilds".to_owned(),
            required_guild_id: REQUIRED_GUILD_ID.to_owned(),
        }
    }
}

impl DiscordConfig {
    /// Whether both halves of the OAuth application credential are present.
    pub fn is_configured(&self) -> bool {
        self.client_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
            && self
                .client_secret
                .as_deref()
                .is_some_and(|secret| !secret.trim().is_empty())
    }
}

/// One-use authorization states, bounded by [`STATE_TTL`].
pub struct DiscordOAuth {
    config: DiscordConfig,
    client: reqwest::Client,
    pending: Mutex<HashMap<String, Instant>>,
}

impl DiscordOAuth {
    pub fn new(config: DiscordConfig) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .expect("the Discord OAuth HTTP client can be constructed");
        Self {
            config,
            client,
            pending: Mutex::new(HashMap::new()),
        }
    }

    pub fn config(&self) -> &DiscordConfig {
        &self.config
    }

    fn create_state(&self) -> Result<String, String> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
        let state: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();

        let Ok(mut pending) = self.pending.lock() else {
            return Err("the Discord sign-in state lock is poisoned".to_owned());
        };
        let now = Instant::now();
        pending.retain(|_, created| now.duration_since(*created) < STATE_TTL);
        pending.insert(state.clone(), now);
        Ok(state)
    }

    /// Consumes a state, returning whether it was issued recently and unused.
    fn consume_state(&self, state: &str) -> bool {
        let Ok(mut pending) = self.pending.lock() else {
            return false;
        };
        let Some(created) = pending.remove(state) else {
            return false;
        };
        created.elapsed() < STATE_TTL
    }

    fn authorize_url(&self, state: &str) -> Result<String, String> {
        let mut url = Url::parse(&self.config.authorize_url).map_err(|error| error.to_string())?;
        url.query_pairs_mut()
            .append_pair(
                "client_id",
                self.config.client_id.as_deref().unwrap_or_default(),
            )
            .append_pair("redirect_uri", &self.config.redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", DISCORD_SCOPE)
            .append_pair("state", state);
        Ok(url.to_string())
    }

    async fn exchange_code(&self, code: &str) -> Result<String, DiscordError> {
        let response = self
            .client
            .post(&self.config.token_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .form(&[
                (
                    "client_id",
                    self.config.client_id.as_deref().unwrap_or_default(),
                ),
                (
                    "client_secret",
                    self.config.client_secret.as_deref().unwrap_or_default(),
                ),
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", self.config.redirect_uri.as_str()),
            ])
            .send()
            .await
            .map_err(|error| DiscordError::upstream(error.to_string()))?;

        let status = response.status();
        let body: serde_json::Value = response
            .json()
            .await
            .map_err(|error| DiscordError::upstream(error.to_string()))?;
        if !status.is_success() {
            let reason = body
                .get("error_description")
                .or_else(|| body.get("error"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("token_exchange_failed");
            return Err(DiscordError::upstream(reason));
        }
        body.get("access_token")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| DiscordError::upstream("missing_access_token"))
    }

    async fn fetch_user(&self, access_token: &str) -> Result<DiscordUser, DiscordError> {
        let response = self
            .client
            .get(&self.config.user_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|error| DiscordError::upstream(error.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(DiscordError::upstream(format!(
                "Discord user endpoint returned HTTP {status}"
            )));
        }
        response
            .json::<DiscordUser>()
            .await
            .map_err(|error| DiscordError::upstream(error.to_string()))
    }

    async fn fetch_guild_ids(&self, access_token: &str) -> Result<Vec<String>, DiscordError> {
        let response = self
            .client
            .get(&self.config.guilds_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|error| DiscordError::upstream(error.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(DiscordError::upstream(format!(
                "Discord guilds endpoint returned HTTP {status}"
            )));
        }
        let guilds: Vec<DiscordGuild> = response
            .json()
            .await
            .map_err(|error| DiscordError::upstream(error.to_string()))?;
        Ok(guilds.into_iter().map(|guild| guild.id).collect())
    }

    /// Whether the pilot is a member of the required Discord server.
    async fn is_in_required_guild(&self, access_token: &str) -> Result<bool, DiscordError> {
        let required = self.config.required_guild_id.clone();
        let guild_ids = self.fetch_guild_ids(access_token).await?;
        Ok(guild_ids.iter().any(|guild_id| guild_id == &required))
    }
}

/// One guild in the current-user guilds list.
#[derive(Deserialize)]
struct DiscordGuild {
    pub id: String,
}

/// `GET /auth/discord/login` — begins the Discord authorization flow.
pub async fn login(AxumState(state): AxumState<State>) -> Response {
    if !state.discord.config().is_configured() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            unconfigured_page(),
        )
            .into_response();
    }

    let Some(state_value) = state.discord.create_state().ok() else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "could_not_start_discord_sign_in",
        );
    };
    let Ok(url) = state.discord.authorize_url(&state_value) else {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "invalid_discord_authorize_url",
        );
    };

    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, url)
        .header(header::CACHE_CONTROL, "no-store")
        .body(axum::body::Body::empty())
        .unwrap()
}

#[derive(Deserialize)]
pub struct CallbackBody {
    pub code: String,
    pub state: String,
}

#[derive(Serialize)]
pub struct CallbackResponse {
    #[serde(rename = "userId")]
    pub user_id: i64,
    pub username: String,
    pub email: String,
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub avatar: Option<String>,
    pub discord: DiscordIdentity,
}

#[derive(Serialize)]
pub struct DiscordIdentity {
    pub id: String,
    pub username: String,
    pub avatar: Option<String>,
}

#[derive(Deserialize)]
pub struct DiscordUser {
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
}

impl DiscordUser {
    fn display_name(&self) -> &str {
        self.global_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&self.username)
    }
}

struct DiscordError(String);

impl DiscordError {
    fn upstream(reason: impl Into<String>) -> Self {
        Self(reason.into())
    }
}

/// `POST /auth/discord/callback` — completes Discord authorization and issues
/// local account tokens.
pub async fn callback(
    AxumState(state): AxumState<State>,
    Json(body): Json<CallbackBody>,
) -> Response {
    if !state.discord.config().is_configured() {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "discord_sign_in_not_configured",
        );
    }
    if body.code.trim().is_empty() || !state.discord.consume_state(body.state.trim()) {
        return json_error(StatusCode::BAD_REQUEST, "invalid_or_expired_discord_state");
    }

    let discord_token = match state.discord.exchange_code(body.code.trim()).await {
        Ok(token) => token,
        Err(error) => {
            tracing::warn!(error = %error.0, "Discord token exchange failed");
            return json_error(StatusCode::BAD_GATEWAY, "discord_token_exchange_failed");
        }
    };
    let user = match state.discord.fetch_user(&discord_token).await {
        Ok(user) => user,
        Err(error) => {
            tracing::warn!(error = %error.0, "Discord profile request failed");
            return json_error(StatusCode::BAD_GATEWAY, "discord_profile_failed");
        }
    };
    if user.id.trim().is_empty()
        || !user.id.bytes().all(|byte| byte.is_ascii_digit())
        || user.username.trim().is_empty()
    {
        return json_error(StatusCode::BAD_GATEWAY, "invalid_discord_profile");
    }

    let in_guild = match state.discord.is_in_required_guild(&discord_token).await {
        Ok(in_guild) => in_guild,
        Err(error) => {
            tracing::warn!(error = %error.0, "Discord guilds request failed");
            return json_error(StatusCode::BAD_GATEWAY, "discord_guilds_failed");
        }
    };
    if !in_guild {
        return json_error(StatusCode::FORBIDDEN, "not_in_required_discord_guild");
    }

    let display_name = user.display_name().to_owned();
    let avatar_hash = user
        .avatar
        .as_deref()
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
        .map(str::to_owned);
    let avatar_url = avatar_url(&user.id, avatar_hash.as_deref());

    let db = state.db.lock().await;
    let account = match crate::db::find_account_by_discord_id(&db, &user.id) {
        Ok(Some(account)) => {
            if let Err(error) = crate::db::update_discord_profile(
                &db,
                account.id,
                &display_name,
                avatar_hash.as_deref(),
            ) {
                tracing::warn!(%error, "could not refresh the Discord profile");
            }
            account
        }
        Ok(None) => match crate::db::create_discord_account(
            &db,
            &user.id,
            &display_name,
            user.email.as_deref(),
            avatar_hash.as_deref(),
        ) {
            Ok(account) => account,
            Err(error) => {
                tracing::error!(%error, "could not create the Discord account");
                return json_error(StatusCode::INTERNAL_SERVER_ERROR, "account_creation_failed");
            }
        },
        Err(error) => {
            tracing::error!(%error, "could not look up the Discord account");
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "account_lookup_failed");
        }
    };
    let tokens = match issue_tokens(&db, account.id) {
        Ok(tokens) => tokens,
        Err(error) => {
            tracing::error!(%error, "could not issue local tokens");
            return json_error(StatusCode::INTERNAL_SERVER_ERROR, "token_issuance_failed");
        }
    };

    Json(CallbackResponse {
        user_id: account.id,
        username: account.username,
        email: account.email,
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        avatar: avatar_url,
        discord: DiscordIdentity {
            id: user.id,
            username: display_name,
            avatar: avatar_hash,
        },
    })
    .into_response()
}

/// Builds the Discord CDN URL of an account's avatar, when it has one.
pub fn avatar_url(discord_id: &str, avatar: Option<&str>) -> Option<String> {
    avatar
        .filter(|hash| !hash.is_empty() && discord_id.bytes().all(|byte| byte.is_ascii_digit()))
        .map(|hash| format!("https://cdn.discordapp.com/avatars/{discord_id}/{hash}.png"))
}

/// Returns the Discord avatar URL to publish in the efbX validation response.
pub fn avatar_for_account(account: &crate::db::Account) -> Option<String> {
    let discord_id = account.discord_id.as_deref()?;
    avatar_url(discord_id, account.discord_avatar.as_deref())
}

fn json_error(status: StatusCode, error: &'static str) -> Response {
    (status, Json(serde_json::json!({ "error": error }))).into_response()
}

fn unconfigured_page() -> String {
    "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
     <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
     <title>OpenEFB — Discord sign-in not configured</title></head>\
     <body style=\"background:#171a21;color:#e5fff6;font:16px system-ui;text-align:center;padding:12vh 24px\">\
     <h1>Discord sign-in is not configured</h1>\
     <p>Set <code>OPENEFB_BACKEND_DISCORD_CLIENT_ID</code> and \
     <code>OPENEFB_BACKEND_DISCORD_CLIENT_SECRET</code> on the OpenEFB cloud service, \
     and register <code>http://localhost:35810/oauth/discord/callback</code> \
     as an OAuth2 redirect URI in your Discord application.</p>\
     </body></html>"
        .to_owned()
}
