//! The contract of the routes of the efbx.io backend.
//!
//! The tests start the backend on a port of their own and they read the
//! routes the way that the client app reads them: with the same paths, the
//! same methods, the same headers and the same shapes of the answers.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use openefb_efbx_backend::{ServerConfig, ServerHandle};
use serde_json::{json, Value};

/// The backend that the tests read.
struct Backend {
    address: SocketAddr,
    client: reqwest::Client,
    /// The folder that holds the documents of the backend.
    ///
    /// The folder lives as long as the backend, so that the backend reads
    /// and writes its documents in it.
    _directory: tempfile::TempDir,
    server: Option<ServerHandle>,
}

impl Backend {
    /// Starts the backend on a port of its own.
    async fn start() -> Self {
        Self::start_with_key(None).await
    }

    /// Starts the backend on a port of its own, with the key of the
    /// encrypted application archives when the caller names it.
    async fn start_with_key(aes_code: Option<&str>) -> Self {
        let directory = tempfile::tempdir().expect("the folder of the test");
        let config = ServerConfig {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            data_root: PathBuf::from(directory.path()),
            public_base: String::new(),
            auth_origin: String::new(),
            connector_origin: "http://localhost:35810".to_owned(),
            aes_code: aes_code.map(str::to_owned),
            adopt_sessions: true,
        };
        Self::start_with(config, directory).await
    }

    /// Starts the backend with the configuration that the caller names.
    async fn start_with(config: ServerConfig, directory: tempfile::TempDir) -> Self {
        let server = ServerHandle::start(config)
            .await
            .expect("the backend starts");
        let address = server.local_addr;
        Self {
            address,
            client: reqwest::Client::builder()
                .build()
                .expect("the client of the test"),
            _directory: directory,
            server: Some(server),
        }
    }

    /// The address of the backend.
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    /// Registers an account and returns its access code.
    async fn register(&self) -> String {
        let response = self
            .client
            .post(self.url("/account/register"))
            .json(&json!({ "username": "Pilot", "email": "pilot@example.com" }))
            .send()
            .await
            .expect("the request of the registration");
        assert_eq!(response.status(), 200);
        let document: Value = response
            .json()
            .await
            .expect("the answer of the registration");
        document["accessCode"]
            .as_str()
            .expect("the access code of the account")
            .to_owned()
    }

    /// Reads a route with the access code of the account.
    async fn get(&self, path: &str, token: &str) -> reqwest::Response {
        self.client
            .get(self.url(path))
            .bearer_auth(token)
            .send()
            .await
            .expect("the request of the test")
    }

    /// Writes a route with the access code of the account.
    async fn post(&self, path: &str, token: &str, body: Value) -> reqwest::Response {
        self.client
            .post(self.url(path))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .expect("the request of the test")
    }

    /// The data root of the backend.
    fn data_root(&self) -> &Path {
        self._directory.path()
    }

    /// The user id of the account that the access code names.
    async fn user_id(&self, token: &str) -> String {
        let response = self
            .client
            .get(self.url(&format!("/auth/validate.php?code={token}&timeZone=UTC")))
            .send()
            .await
            .expect("the request of the validation");
        document(response).await["userId"]
            .as_str()
            .expect("the user id of the account")
            .to_owned()
    }

    /// Writes the per-user catalogue document of an account, creating the
    /// account folder if needed.
    fn write_user_catalogue(&self, user_id: &str, content: &str) {
        let path = self
            .data_root()
            .join("users")
            .join(user_id)
            .join(openefb_efbx_backend::CATALOGUE_FILE_NAME);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&path, content).expect("write the catalogue");
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
    }
}

/// The document of the answer of a request.
async fn document(response: reqwest::Response) -> Value {
    response.json().await.expect("the answer of the route")
}

#[tokio::test]
async fn answers_the_health_and_the_status_of_the_backend() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url("/health"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    assert_eq!(document(response).await["status"], json!("ok"));

    let response = backend
        .client
        .get(backend.url("/status"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    assert_eq!(document(response).await["accounts"], json!(0));
}

#[tokio::test]
async fn validates_the_session_of_the_account() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .client
        .get(backend.url(&format!(
            "/auth/validate.php?code={token}&timeZone=Europe%2FHelsinki"
        )))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_eq!(answer["status"], json!("valid"));
    assert_eq!(answer["username"], json!("Pilot"));
    assert_eq!(answer["useremail"], json!("pilot@example.com"));
    assert_eq!(answer["isPremium"], json!(false));
    assert!(answer["userId"].as_str().is_some());
    assert!(answer["macRet"].as_str().is_some());
}

#[tokio::test]
async fn refuses_a_session_that_it_does_not_know() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url("/auth/validate.php?code=unknown&timeZone=UTC"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_ne!(answer["status"], json!("valid"));
}

#[tokio::test]
async fn renews_the_session_of_the_account() {
    let backend = Backend::start().await;
    let token = backend.register().await;
    let refresh = backend
        .client
        .get(backend.url("/auth/validate.php?code=unknown"))
        .send()
        .await
        .ok();

    // The registration gives the refresh token of the account.
    let response = backend
        .client
        .post(backend.url("/account/register"))
        .json(&json!({ "username": "Second", "email": "second@example.com" }))
        .send()
        .await
        .expect("the request of the registration");
    let answer = document(response).await;
    let refresh_token = answer["refreshToken"]
        .as_str()
        .expect("the refresh token of the account")
        .to_owned();

    let response = backend
        .client
        .post(backend.url("/auth/refreshTokens.php"))
        .form(&[("refresh_token", refresh_token.as_str())])
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert!(answer["token"].as_str().is_some());
    assert_ne!(answer["token"], json!(token));
    let _ = refresh;
}

#[tokio::test]
async fn refuses_a_renewal_without_a_refresh_token() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .post(backend.url("/auth/refreshTokens.php"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.expect("the answer"), "invalid");
}

#[tokio::test]
async fn names_the_stream_of_the_account() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .post(
            "/version/checkVersion.php?macEnt=identity",
            &token,
            json!({ "currentVersion": "1.0.0", "macEnt": "identity" }),
        )
        .await;
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_eq!(answer["success"], json!(true));
    assert_eq!(answer["deviceKnown"], json!(true));
    assert_eq!(answer["stream"], json!("public"));
    assert!(answer["latestVersion"].as_str().is_some());
    assert!(answer["autoDownload"].as_str().is_some());
}

#[tokio::test]
async fn serves_the_catalogue_of_the_account_and_of_the_store() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .get("/php/getUserApps.php?dataUserID=1&stream=public", &token)
        .await;
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert!(answer["apps"].is_object());
    assert!(answer["appOrder"].is_array());

    let response = backend
        .get("/php/getAppStoreData.php?stream=public", &token)
        .await;
    assert_eq!(response.status(), 200);
    // The original writes three line breaks before the catalogue.
    let text = response.text().await.expect("the answer of the store");
    assert!(text.starts_with("\n\n\n"));
    let answer: Value = serde_json::from_str(&text).expect("the catalogue of the store");
    assert!(answer.is_object());
}

#[tokio::test]
async fn refuses_the_catalogue_without_an_access_code() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url("/php/getUserApps.php?dataUserID=1&stream=public"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 401);
}

#[tokio::test]
async fn keeps_the_order_of_the_applications_of_the_account() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .post(
            "/php/updateUserApp.php?stream=public",
            &token,
            json!({ "appOrder": ["first", "second"] }),
        )
        .await;
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_eq!(answer["success"], json!(true));
    assert_eq!(answer["appOrder"], json!(["first", "second"]));

    let response = backend
        .get("/php/getUserApps.php?dataUserID=1&stream=public", &token)
        .await;
    assert!(response
        .headers()
        .get("x-efbx-app-order-revision")
        .is_some());
    let answer = document(response).await;
    assert_eq!(answer["appOrder"], json!(["first", "second"]));
}

#[tokio::test]
async fn adds_and_removes_the_applications_of_the_account() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .post(
            "/apps/addUserApp.php?stream=public",
            &token,
            json!({ "appID": "42" }),
        )
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(document(response).await["success"], json!(true));

    let response = backend
        .get("/php/getUserApps.php?dataUserID=1&stream=public", &token)
        .await;
    let answer = document(response).await;
    assert_eq!(answer["apps"]["42"]["folderName"], json!("42"));

    let response = backend
        .post(
            "/apps/removeUserApp.php?stream=public",
            &token,
            json!({ "appID": "42" }),
        )
        .await;
    assert_eq!(response.status(), 200);

    let response = backend
        .get("/php/getUserApps.php?dataUserID=1&stream=public", &token)
        .await;
    let answer = document(response).await;
    assert!(answer["apps"]["42"].is_null());
}

#[tokio::test]
async fn answers_the_summary_of_the_billing_of_the_account() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .get("/billing/summary-paddle.php?stream=public", &token)
        .await;
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_eq!(answer["success"], json!(true));
    assert_eq!(answer["isPremium"], json!(false));
    assert_eq!(answer["plan"], json!("free"));
}

#[tokio::test]
async fn refuses_a_flow_of_the_portal_that_it_does_not_know() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .post(
            "/billing/create-paddle-portal.php",
            &token,
            json!({ "flow": "manage" }),
        )
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(document(response).await["flow"], json!("manage"));

    let response = backend
        .post(
            "/billing/create-paddle-portal.php",
            &token,
            json!({ "flow": "unknown" }),
        )
        .await;
    assert_eq!(response.status(), 400);
}

#[tokio::test]
async fn keeps_the_key_of_the_developer_of_the_account() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend.get("/developer/keys.php", &token).await;
    assert_eq!(response.status(), 200);
    assert_eq!(document(response).await["key"], json!(""));

    let response = backend
        .post("/developer/keys.php", &token, json!({ "key": "abc" }))
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(document(response).await["key"], json!("abc"));

    let response = backend.get("/developer/keys.php", &token).await;
    assert_eq!(document(response).await["key"], json!("abc"));

    let response = backend
        .client
        .delete(backend.url("/developer/keys.php"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);

    let response = backend.get("/developer/keys.php", &token).await;
    assert_eq!(document(response).await["key"], json!(""));
}

#[tokio::test]
async fn answers_the_pages_of_the_data_of_the_developers() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend.get("/data/index.php?page=streams", &token).await;
    assert_eq!(response.status(), 200);
    let text = response.text().await.expect("the answer of the page");
    assert!(text.contains("efbx-data"));

    let response = backend.get("/data/users.php?page=users", &token).await;
    assert_eq!(response.status(), 200);
}

#[tokio::test]
async fn links_the_account_with_discord() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend.get("/discord/status.php", &token).await;
    assert_eq!(response.status(), 200);
    assert_eq!(document(response).await["connected"], json!(false));

    let response = backend
        .post(
            "/discord/connect.php",
            &token,
            json!({ "guild": "123456789012345678" }),
        )
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(document(response).await["connected"], json!(true));

    let response = backend.get("/discord/status.php", &token).await;
    assert_eq!(document(response).await["connected"], json!(true));

    let response = backend
        .post("/discord/disconnect.php", &token, json!({}))
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(document(response).await["connected"], json!(false));
}

#[tokio::test]
async fn prepares_and_delivers_the_screenshot_of_discord() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .post(
            "/discord/prepareScreenshotPost.php",
            &token,
            json!({ "caption": "Hello", "size": 3, "mime": "image/png" }),
        )
        .await;
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_eq!(answer["success"], json!(true));
    let ticket = answer["ticket"]
        .as_str()
        .expect("the ticket of the screenshot")
        .to_owned();

    let response = backend
        .client
        .post(backend.url("/reserve"))
        .bearer_auth(&ticket)
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 204);

    let response = backend
        .client
        .post(backend.url("/upload"))
        .bearer_auth(&ticket)
        .header("content-type", "image/png")
        .body(vec![1u8, 2, 3])
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_eq!(answer["results"][0]["success"], json!(true));
}

#[tokio::test]
async fn refuses_a_ticket_that_it_does_not_know() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .post(backend.url("/reserve"))
        .bearer_auth("unknown")
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 401);
}

#[tokio::test]
async fn links_the_account_with_raven() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .post("/raven/link.php", &token, json!({ "action": "link" }))
        .await;
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_eq!(answer["linked"], json!(true));
    assert!(answer["challenge"].as_str().is_some());

    let response = backend
        .post("/raven/link.php", &token, json!({ "action": "unlink" }))
        .await;
    assert_eq!(document(response).await["linked"], json!(false));
}

#[tokio::test]
async fn renames_the_account() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .post(
            "/user/updateUsername.php",
            &token,
            json!({ "username": "NewPilot" }),
        )
        .await;
    assert_eq!(response.status(), 200);
    assert_eq!(document(response).await["username"], json!("NewPilot"));

    let response = backend
        .post(
            "/user/updateUsername.php",
            &token,
            json!({ "username": "x" }),
        )
        .await;
    assert_eq!(response.status(), 400);
}

#[tokio::test]
async fn serves_the_social_network_of_the_account() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend.get("/social/friends.php", &token).await;
    assert_eq!(response.status(), 200);
    assert!(document(response).await["friends"].is_array());

    let response = backend
        .post("/social/sendRequest.php", &token, json!({ "userID": "42" }))
        .await;
    assert_eq!(response.status(), 200);

    let response = backend.get("/social/requests.php", &token).await;
    let answer = document(response).await;
    assert_eq!(answer["requests"], json!(["42"]));

    let response = backend.get("/social/search.php?q=pilot", &token).await;
    assert_eq!(response.status(), 200);

    let response = backend.get("/social/search.php?q=x", &token).await;
    assert_eq!(response.status(), 400);
}

#[tokio::test]
async fn keeps_the_scores_of_the_game_of_the_bird_that_flies() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .post(backend.url("/php/flappybirdStoreScore.php"))
        .form(&[("userID", "42"), ("score", "120")])
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);

    let response = backend
        .client
        .get(backend.url("/get/flappybirdLeaderboard.php?userID=42"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_eq!(answer["leaderboard"][0]["score"], json!(120));
}

#[tokio::test]
async fn refuses_a_score_that_it_cannot_read() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .post(backend.url("/php/flappybirdStoreScore.php"))
        .form(&[("userID", "0"), ("score", "120")])
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 400);
}

#[tokio::test]
async fn lends_the_ticket_of_the_map_of_the_wind() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .client
        .post(backend.url("/windy/embed-ticket.php"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert!(answer["ticket"].as_str().is_some());
}

#[tokio::test]
async fn answers_the_connections_of_the_flights() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url(
            "/flight/connections.php?airport=EGLL&arrivalUtc=2026-01-01T00:00:00Z\
             &minimumMinutes=60&windowMinutes=120",
        ))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_eq!(answer["airport"], json!("EGLL"));
    assert!(answer["connections"].is_array());
}

#[tokio::test]
async fn serves_the_weather_of_the_airports() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url("/v1/aviation?ids=EGLL,KBOS"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert!(answer.is_object());

    let response = backend
        .client
        .get(backend.url("/v1/aviation?ids=EGL"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 400);
}

#[tokio::test]
async fn reports_the_tiles_that_it_does_not_hold() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url("/pmtiles3/airport.pmtiles"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 502);

    let response = backend
        .client
        .get(backend.url("/pmtiles3/../secret.pmtiles"))
        .send()
        .await
        .expect("the request of the test");
    assert!(response.status().is_client_error() || response.status().is_success());
}

#[tokio::test]
async fn reports_the_packages_that_it_does_not_hold() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url("/download.php?file=missing&stream=public"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 404);

    let response = backend
        .client
        .get(backend.url("/download.php?stream=public"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 400);
}

#[tokio::test]
async fn serves_the_manifest_of_the_history_of_vatsim() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url("/history/v1/manifest.json"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert!(answer["chunks"].is_array());
}

#[tokio::test]
async fn reports_the_charts_that_it_does_not_hold_yet() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url("/charts/getCharts.php?endpoint=listCharts"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 503);
    let answer = document(response).await;
    assert_eq!(answer["status"], json!("error"));

    let response = backend
        .client
        .get(backend.url("/charts/getCharts.php?endpoint=unknown"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 400);
}

#[tokio::test]
async fn answers_the_code_of_the_application_of_the_mobile_phone() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .client
        .post(backend.url("/?action=connector-mobile-qr"))
        .bearer_auth(&token)
        .json(&json!({ "platform": "android" }))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    let url = answer["url"].as_str().expect("the signed address");
    assert!(url.contains("action=mobile-scan"));
    assert!(url.contains("t="));
}

#[tokio::test]
async fn refuses_the_code_of_the_mobile_phone_without_a_session() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .post(backend.url("/?action=connector-mobile-qr"))
        .json(&json!({ "platform": "android" }))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 401);
}

#[tokio::test]
async fn binds_the_account_to_the_identity_of_the_installation() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .post(backend.url("/account/register"))
        .json(&json!({
            "username": "Pilot",
            "email": "pilot@example.com",
            "deviceIdentity": "a".repeat(64),
        }))
        .send()
        .await
        .expect("the request of the registration");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    let token = answer["accessCode"].as_str().expect("the code").to_owned();

    let response = backend
        .client
        .get(backend.url(&format!("/auth/validate.php?code={token}&timeZone=UTC")))
        .send()
        .await
        .expect("the request of the test");
    let answer = document(response).await;
    assert_eq!(answer["macRet"], json!("a".repeat(64)));
}

#[tokio::test]
async fn binds_the_identity_that_a_request_names_when_the_account_has_none() {
    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .client
        .get(backend.url(&format!(
            "/auth/validate.php?code={token}&timeZone=UTC&macEnt={}",
            "b".repeat(64)
        )))
        .send()
        .await
        .expect("the request of the test");
    let answer = document(response).await;
    assert_eq!(answer["macRet"], json!("b".repeat(64)));
}

#[tokio::test]
async fn hands_the_configured_key_of_the_archives_to_the_account() {
    // The key of the archives that are already installed.
    let key = "bWVhcy1hcmUtbm90LWEtcmVhbC1rZXktZm9yLWVmYng=";
    let backend = Backend::start_with_key(Some(key)).await;
    let token = backend.register().await;

    let response = backend
        .client
        .get(backend.url(&format!("/auth/validate.php?code={token}&timeZone=UTC")))
        .send()
        .await
        .expect("the request of the test");
    let answer = document(response).await;
    assert_eq!(answer["aesCode"], json!(key));
}

#[tokio::test]
async fn hands_a_key_of_base64_to_the_account_when_none_is_configured() {
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;

    let backend = Backend::start().await;
    let token = backend.register().await;

    let response = backend
        .client
        .get(backend.url(&format!("/auth/validate.php?code={token}&timeZone=UTC")))
        .send()
        .await
        .expect("the request of the test");
    let answer = document(response).await;
    let key = answer["aesCode"].as_str().expect("the key of the account");
    let decoded = BASE64
        .decode(key)
        .expect("the key of the account is Base64");
    assert!(
        matches!(decoded.len(), 16 | 24 | 32),
        "the key of the account has the length of an AES key: {}",
        decoded.len()
    );
}

#[tokio::test]
async fn reads_the_key_of_the_archives_from_the_data_root() {
    let directory = tempfile::tempdir().expect("the folder of the test");
    let key = "bWVhcy1hcmUtbm90LWEtcmVhbC1rZXktZm9yLWVmYng=";
    std::fs::write(
        directory
            .path()
            .join(openefb_efbx_backend::ARCHIVE_KEY_FILE_NAME),
        format!("{key}\n"),
    )
    .expect("write the key of the archives");

    let config = ServerConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_root: PathBuf::from(directory.path()),
        public_base: String::new(),
        auth_origin: String::new(),
        connector_origin: "http://localhost:35810".to_owned(),
        aes_code: None,
        adopt_sessions: true,
    };
    let server = ServerHandle::start(config)
        .await
        .expect("the backend starts");
    let address = server.local_addr;
    let client = reqwest::Client::builder().build().expect("the client");

    let response = client
        .post(format!("http://{address}/account/register"))
        .json(&json!({ "username": "Pilot", "email": "pilot@example.com" }))
        .send()
        .await
        .expect("the request of the registration");
    assert_eq!(response.status(), 200);
    let answer: Value = response
        .json()
        .await
        .expect("the answer of the registration");
    let token = answer["accessCode"].as_str().expect("the code").to_owned();

    let response = client
        .get(format!(
            "http://{address}/auth/validate.php?code={token}&timeZone=UTC"
        ))
        .send()
        .await
        .expect("the request of the validation");
    assert_eq!(response.status(), 200);
    let answer: Value = response.json().await.expect("the answer of the validation");
    assert_eq!(answer["aesCode"], json!(key));
}

#[tokio::test]
async fn gives_an_account_the_configured_key_when_it_validates() {
    // The key of the archives that are already installed.
    let key = "bWVhcy1hcmUtbm90LWEtcmVhbC1rZXktZm9yLWVmYng=";
    let backend = Backend::start().await;
    let token = backend.register().await;

    // The account keeps the key that it received when it was created.
    let response = backend
        .client
        .get(backend.url(&format!("/auth/validate.php?code={token}&timeZone=UTC")))
        .send()
        .await
        .expect("the request of the test");
    let answer = document(response).await;
    assert_ne!(answer["aesCode"], json!(key));

    // A backend that names a key gives it to every account.
    let backend = Backend::start_with_key(Some(key)).await;
    let token = backend.register().await;
    let response = backend
        .client
        .get(backend.url(&format!("/auth/validate.php?code={token}&timeZone=UTC")))
        .send()
        .await
        .expect("the request of the test");
    let answer = document(response).await;
    assert_eq!(answer["aesCode"], json!(key));
}

#[tokio::test]
async fn adopts_the_session_of_an_installation_that_it_does_not_know() {
    // The key of the archives that are already installed.
    let key = "bWVhcy1hcmUtbm90LWEtcmVhbC1rZXktZm9yLWVmYng=";
    let backend = Backend::start_with_key(Some(key)).await;

    // The installed efbX presents the session that it kept of the original
    // backend, and the backend adopts it.
    let response = backend
        .client
        .post(backend.url("/auth/refreshTokens.php"))
        .form(&[("refresh_token", "the-session-of-the-installation")])
        .send()
        .await
        .expect("the request of the renewal");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    let token = answer["token"].as_str().expect("the new code").to_owned();
    assert_eq!(
        answer["refresh_token"],
        json!("the-session-of-the-installation")
    );

    let response = backend
        .client
        .get(backend.url(&format!("/auth/validate.php?code={token}&timeZone=UTC")))
        .send()
        .await
        .expect("the request of the validation");
    let answer = document(response).await;
    assert_eq!(answer["status"], json!("valid"));
    assert_eq!(answer["aesCode"], json!(key));
    assert_ne!(answer["userId"], json!(""));
}

#[tokio::test]
async fn refuses_the_session_of_an_installation_when_the_adoption_is_off() {
    let directory = tempfile::tempdir().expect("the folder of the test");
    let config = ServerConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_root: PathBuf::from(directory.path()),
        public_base: String::new(),
        auth_origin: String::new(),
        connector_origin: "http://localhost:35810".to_owned(),
        aes_code: None,
        adopt_sessions: false,
    };
    let backend = Backend::start_with(config, directory).await;

    let response = backend
        .client
        .post(backend.url("/auth/refreshTokens.php"))
        .form(&[("refresh_token", "the-session-of-the-installation")])
        .send()
        .await
        .expect("the request of the renewal");
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.expect("the answer"), "invalid");
}

#[tokio::test]
async fn serves_the_catalogue_of_the_account_from_its_own_document() {
    let directory = tempfile::tempdir().expect("the folder of the test");
    let key = "bWVhcy1hcmUtbm90LWEtcmVhbC1rZXktZm9yLWVmYng=";
    std::fs::write(
        directory
            .path()
            .join(openefb_efbx_backend::ARCHIVE_KEY_FILE_NAME),
        format!("{key}\n"),
    )
    .expect("write the key of the archives");

    let config = ServerConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_root: PathBuf::from(directory.path()),
        public_base: String::new(),
        auth_origin: String::new(),
        connector_origin: "http://localhost:35810".to_owned(),
        aes_code: None,
        adopt_sessions: true,
    };
    let backend = Backend::start_with(config, directory).await;
    let token = backend.register().await;
    let user_id = backend.user_id(&token).await;

    // The catalogue of the account lives in its own document, not in a global
    // one shared by every account.
    backend.write_user_catalogue(
        &user_id,
        r#"{
            "apps": {
                "42": { "folderName": "42", "appName": "Route manual" },
                "7": { "folderName": "7", "appName": "Moving map" }
            },
            "appOrder": ["7", "42"],
            "orderRevision": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        }"#,
    );

    let response = backend
        .client
        .get(backend.url("/php/getUserApps.php?dataUserID=1&stream=public&includeOrder=1"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("the request of the catalogue");
    assert_eq!(response.status(), 200);
    let revision = response
        .headers()
        .get("x-efbx-app-order-revision")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let answer = document(response).await;
    assert_eq!(answer["apps"]["42"]["appName"], json!("Route manual"));
    assert_eq!(answer["apps"]["7"]["appName"], json!("Moving map"));
    assert_eq!(answer["appOrder"], json!(["7", "42"]));

    // The revision of the order of the account travels in the header that
    // the client app reads.
    assert_eq!(revision.len(), 64);
}

#[tokio::test]
async fn serves_a_different_catalogue_to_each_account() {
    let directory = tempfile::tempdir().expect("the folder of the test");
    let config = ServerConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_root: PathBuf::from(directory.path()),
        public_base: String::new(),
        auth_origin: String::new(),
        connector_origin: "http://localhost:35810".to_owned(),
        aes_code: None,
        adopt_sessions: true,
    };
    let backend = Backend::start_with(config, directory).await;

    // Two accounts, each with its own catalogue document.
    let first_token = backend.register().await;
    let first_user_id = backend.user_id(&first_token).await;
    backend.write_user_catalogue(
        &first_user_id,
        r#"{ "apps": { "42": { "folderName": "42" } }, "appOrder": ["42"] }"#,
    );

    let second_token = backend.register().await;
    let second_user_id = backend.user_id(&second_token).await;
    backend.write_user_catalogue(
        &second_user_id,
        r#"{ "apps": { "7": { "folderName": "7" } }, "appOrder": ["7"] }"#,
    );

    let response = backend
        .client
        .get(backend.url("/php/getUserApps.php?dataUserID=1&stream=public"))
        .bearer_auth(&first_token)
        .send()
        .await
        .expect("the request of the catalogue");
    let first = document(response).await;
    assert_eq!(
        first["apps"].as_object().expect("the applications").len(),
        1
    );
    assert_eq!(first["apps"]["42"]["folderName"], json!("42"));
    assert_eq!(first["appOrder"], json!(["42"]));

    let response = backend
        .client
        .get(backend.url("/php/getUserApps.php?dataUserID=1&stream=public"))
        .bearer_auth(&second_token)
        .send()
        .await
        .expect("the request of the catalogue");
    let second = document(response).await;
    assert_eq!(
        second["apps"].as_object().expect("the applications").len(),
        1
    );
    assert_eq!(second["apps"]["7"]["folderName"], json!("7"));
    assert_eq!(second["appOrder"], json!(["7"]));
}

#[tokio::test]
async fn migrates_the_legacy_global_catalogue_into_the_account_document() {
    let directory = tempfile::tempdir().expect("the folder of the test");
    // The legacy global catalogue and the session of the sync tool.
    std::fs::write(
        directory.path().join(openefb_efbx_backend::CATALOGUE_FILE_NAME),
        r#"{ "apps": { "42": { "folderName": "42", "appName": "Route manual" } }, "appOrder": ["42"] }"#,
    )
    .expect("write the global catalogue");
    std::fs::write(
        directory.path().join("auth.json"),
        r#"{ "accessCode": "my-code", "refreshToken": "refresh-1" }"#,
    )
    .expect("write the session");
    // The account that the session belongs to.
    std::fs::write(
        directory.path().join("accounts.json"),
        r#"{ "my-code": { "userId": "7", "username": "Pilot", "refreshToken": "refresh-1" } }"#,
    )
    .expect("write the accounts");

    let config = ServerConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_root: PathBuf::from(directory.path()),
        public_base: String::new(),
        auth_origin: String::new(),
        connector_origin: "http://localhost:35810".to_owned(),
        aes_code: None,
        adopt_sessions: true,
    };
    let backend = Backend::start_with(config, directory).await;

    // The migration ran on startup and the catalogue is served to the account
    // that the session belongs to, so the pilot does not lose their home screen.
    let response = backend
        .client
        .get(backend.url("/php/getUserApps.php?dataUserID=1&stream=public"))
        .bearer_auth("my-code")
        .send()
        .await
        .expect("the request of the catalogue");
    assert_eq!(response.status(), 200);
    let answer = document(response).await;
    assert_eq!(answer["apps"]["42"]["folderName"], json!("42"));
    assert_eq!(answer["apps"]["42"]["appName"], json!("Route manual"));
    assert_eq!(answer["appOrder"], json!(["42"]));
}

#[tokio::test]
async fn layers_the_applications_of_the_account_over_its_own_catalogue() {
    let directory = tempfile::tempdir().expect("the folder of the test");
    let config = ServerConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_root: PathBuf::from(directory.path()),
        public_base: String::new(),
        auth_origin: String::new(),
        connector_origin: "http://localhost:35810".to_owned(),
        aes_code: None,
        adopt_sessions: true,
    };
    let backend = Backend::start_with(config, directory).await;
    let token = backend.register().await;
    let user_id = backend.user_id(&token).await;

    // The placed catalogue of the account lives in its own document.
    backend.write_user_catalogue(
        &user_id,
        r#"{ "apps": { "42": { "folderName": "42" } }, "appOrder": ["42"] }"#,
    );

    // The pilot adds an application in the app.
    let response = backend
        .client
        .post(backend.url("/apps/addUserApp.php?stream=public"))
        .bearer_auth(&token)
        .json(&json!({ "appID": "13" }))
        .send()
        .await
        .expect("the request of the store");
    assert_eq!(response.status(), 200);

    let response = backend
        .client
        .get(backend.url("/php/getUserApps.php?dataUserID=1&stream=public&includeOrder=1"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("the request of the catalogue");
    let answer = document(response).await;
    assert_eq!(answer["apps"]["42"]["folderName"], json!("42"));
    assert_eq!(answer["apps"]["13"]["folderName"], json!("13"));
    assert_eq!(answer["appOrder"], json!(["42", "13"]));

    // The pilot removes the application of the placed catalogue, and the
    // removal is kept.
    let response = backend
        .client
        .post(backend.url("/apps/removeUserApp.php?stream=public"))
        .bearer_auth(&token)
        .json(&json!({ "appID": "42" }))
        .send()
        .await
        .expect("the request of the store");
    assert_eq!(response.status(), 200);

    let response = backend
        .client
        .get(backend.url("/php/getUserApps.php?dataUserID=1&stream=public&includeOrder=1"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("the request of the catalogue");
    let answer = document(response).await;
    assert!(answer["apps"].get("42").is_none());
    assert_eq!(answer["apps"]["13"]["folderName"], json!("13"));
}

#[tokio::test]
async fn serves_the_page_of_the_portal_of_the_account() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url("/"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let text = response.text().await.expect("the answer of the page");
    assert!(text.contains("efbx-sign-in"));
    assert!(text.contains("/efbx/admin/macent"));
}

#[tokio::test]
async fn reports_a_route_that_it_does_not_know() {
    let backend = Backend::start().await;

    let response = backend
        .client
        .get(backend.url("/unknown/route"))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 404);
    assert_eq!(document(response).await["error"], json!("unknown_endpoint"));
}

#[tokio::test]
async fn keeps_the_accounts_of_the_backend_between_two_runs() {
    let directory = tempfile::tempdir().expect("the folder of the test");
    let root = PathBuf::from(directory.path());

    let token = {
        let config = ServerConfig {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            data_root: root.clone(),
            public_base: String::new(),
            auth_origin: String::new(),
            connector_origin: "http://localhost:35810".to_owned(),
            aes_code: None,
            adopt_sessions: true,
        };
        let server = ServerHandle::start(config)
            .await
            .expect("the backend starts");
        let address = server.local_addr;
        let client = reqwest::Client::builder().build().expect("the client");
        let response = client
            .post(format!("http://{address}/account/register"))
            .json(&json!({ "username": "Pilot", "email": "pilot@example.com" }))
            .send()
            .await
            .expect("the request of the registration");
        let answer: Value = response
            .json()
            .await
            .expect("the answer of the registration");
        let token = answer["accessCode"].as_str().expect("the code").to_owned();
        let mut server = server;
        server.stop();
        token
    };

    let config = ServerConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_root: root,
        public_base: String::new(),
        auth_origin: String::new(),
        connector_origin: "http://localhost:35810".to_owned(),
        aes_code: None,
        adopt_sessions: true,
    };
    let mut server = ServerHandle::start(config)
        .await
        .expect("the backend starts");
    let address = server.local_addr;
    let client = reqwest::Client::builder().build().expect("the client");
    let response = client
        .get(format!(
            "http://{address}/auth/validate.php?code={token}&timeZone=UTC"
        ))
        .send()
        .await
        .expect("the request of the test");
    assert_eq!(response.status(), 200);
    let answer: Value = response.json().await.expect("the answer of the validation");
    assert_eq!(answer["status"], json!("valid"));
    server.stop();
}
