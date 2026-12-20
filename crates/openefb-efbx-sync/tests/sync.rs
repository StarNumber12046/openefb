//! The integration of the tool with the local backend.
//!
//! The tests drive the tool against a backend of their own that acts as the
//! original one, and they assert that the documents that the tool writes make
//! a second backend serve the same catalogue of the applications.

use std::net::SocketAddr;
use std::path::PathBuf;

use openefb_efbx_backend::{ServerConfig, ServerHandle};
use openefb_efbx_sync::{run, Options};
use serde_json::{json, Value};

/// The backend that the tests read.
struct Backend {
    address: SocketAddr,
    client: reqwest::Client,
    _directory: tempfile::TempDir,
    server: Option<ServerHandle>,
}

impl Backend {
    /// Starts a backend on a port of its own.
    async fn start() -> Self {
        Self::start_with_adopt_sessions(true).await
    }

    /// Starts a backend on a port of its own, with the adoption of the
    /// unknown sessions when the caller names it.
    async fn start_with_adopt_sessions(adopt: bool) -> Self {
        let directory = tempfile::tempdir().expect("the folder of the test");
        let config = ServerConfig {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            data_root: PathBuf::from(directory.path()),
            public_base: String::new(),
            connector_origin: "http://localhost:35810".to_owned(),
            aes_code: None,
            adopt_sessions: adopt,
        };
        let server = ServerHandle::start(config)
            .await
            .expect("the backend starts");
        let address = server.local_addr;
        Self {
            address,
            client: reqwest::Client::builder().build().expect("the client"),
            _directory: directory,
            server: Some(server),
        }
    }

    /// The origin of the backend.
    fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The data root of the backend.
    fn data_root(&self) -> PathBuf {
        PathBuf::from(self._directory.path())
    }

    /// Registers an account and answers its access code and its refresh
    /// token.
    async fn register(&self) -> (String, String) {
        let response = self
            .client
            .post(format!("{}/account/register", self.origin()))
            .json(&json!({ "username": "Pilot", "email": "pilot@example.com" }))
            .send()
            .await
            .expect("the request of the registration");
        assert_eq!(response.status(), 200);
        let answer: Value = response.json().await.expect("the answer");
        let code = answer["accessCode"].as_str().expect("the code").to_owned();
        let refresh = answer["refreshToken"]
            .as_str()
            .expect("the refresh token")
            .to_owned();
        (code, refresh)
    }

    /// Adds an application to the account.
    async fn add_app(&self, token: &str, id: &str) {
        let response = self
            .client
            .post(format!(
                "{}/apps/addUserApp.php?stream=public",
                self.origin()
            ))
            .bearer_auth(token)
            .json(&json!({ "appID": id }))
            .send()
            .await
            .expect("the request of the store");
        assert_eq!(response.status(), 200);
    }

    /// Renews the session of an installation and answers the access code of
    /// the account that the backend adopted.
    async fn adopt(&self, refresh_token: &str) -> String {
        let response = self
            .client
            .post(format!("{}/auth/refreshTokens.php", self.origin()))
            .form(&[("refresh_token", refresh_token)])
            .send()
            .await
            .expect("the request of the renewal");
        assert_eq!(response.status(), 200);
        let answer: Value = response.json().await.expect("the answer");
        answer["token"].as_str().expect("the code").to_owned()
    }

    /// The catalogue that the backend serves to an access code.
    async fn catalogue(&self, token: &str) -> Value {
        let response = self
            .client
            .get(format!(
                "{}/php/getUserApps.php?dataUserID=1&stream=public&includeOrder=1",
                self.origin()
            ))
            .bearer_auth(token)
            .send()
            .await
            .expect("the request of the catalogue");
        assert_eq!(response.status(), 200);
        response.json().await.expect("the answer")
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
    }
}

/// The options of a run of the tool against the two backends.
struct TestRun {
    settings: tempfile::TempDir,
    settings_path: PathBuf,
}

impl TestRun {
    /// The settings that name the session of the installed efbX.
    fn create(access: &str, refresh: &str) -> Self {
        let settings = tempfile::tempdir().expect("the folder of the settings");
        let settings_path = settings.path().join("Settings.json");
        std::fs::write(
            &settings_path,
            serde_json::to_vec_pretty(&json!({
                "root": { "accessCode": access, "refreshToken": refresh },
            }))
            .expect("serialize the settings"),
        )
        .expect("write the settings");
        Self {
            settings,
            settings_path,
        }
    }

    /// The options of the tool, with the session of the tool in its own
    /// document.
    fn options(&self, original: &Backend, target: &Backend) -> Options {
        Options {
            auth_path: Some(self.settings.path().join("auth.json")),
            settings_path: self.settings_path.clone(),
            auth_origin: original.origin(),
            php_origin: original.origin(),
            stream: "public".to_owned(),
            data_root: target.data_root(),
            user_id: None,
            persist_renewal: true,
        }
    }
}

#[tokio::test]
async fn writes_the_catalogue_of_the_original_backend_down() {
    let original = Backend::start().await;
    let (access, refresh) = original.register().await;
    original.add_app(&access, "42").await;
    original.add_app(&access, "7").await;

    let test = TestRun::create(&access, &refresh);
    let target = Backend::start().await;
    // The account must exist in the target backend so that the tool can
    // derive the local user id from the refresh token of its session.
    let token = target.adopt(&refresh).await;

    let outcome = run(&test.options(&original, &target))
        .await
        .expect("the tool runs");

    assert!(!outcome.renewed);
    assert_eq!(outcome.user_id, "1");
    assert_eq!(outcome.apps, 2);
    assert_eq!(outcome.order, 2);
    // The catalogue is written into the per-user document of the account.
    assert!(target
        .data_root()
        .join("users")
        .join("1")
        .join("apps.json")
        .is_file());
    assert!(target.data_root().join("appstore.json").is_file());

    // The tool keeps the session in its own document, and the settings of the
    // installed efbX stay untouched.
    assert!(test.settings.path().join("auth.json").is_file());
    let settings: Value =
        serde_json::from_slice(&std::fs::read(&test.settings_path).expect("read the settings"))
            .expect("parse the settings");
    assert_eq!(settings["root"]["accessCode"], json!(access));

    // The backend serves the catalogue of the account from its own document.
    let catalogue = target.catalogue(&token).await;
    assert_eq!(catalogue["apps"]["42"]["folderName"], json!("42"));
    assert_eq!(catalogue["apps"]["7"]["folderName"], json!("7"));
    assert_eq!(catalogue["appOrder"], json!(["42", "7"]));
}

#[tokio::test]
async fn writes_the_catalogue_of_each_account_to_its_own_document() {
    let first_original = Backend::start().await;
    let (first_access, first_refresh) = first_original.register().await;
    first_original.add_app(&first_access, "42").await;

    let second_original = Backend::start().await;
    let (second_access, second_refresh) = second_original.register().await;
    second_original.add_app(&second_access, "7").await;

    let target = Backend::start().await;
    let first_token = target.adopt(&first_refresh).await;
    let second_token = target.adopt(&second_refresh).await;

    let test = TestRun::create(&first_access, &first_refresh);
    run(&test.options(&first_original, &target))
        .await
        .expect("the tool runs");
    let test = TestRun::create(&second_access, &second_refresh);
    run(&test.options(&second_original, &target))
        .await
        .expect("the tool runs");

    // Each account is served its own catalogue from its own document.
    let first = target.catalogue(&first_token).await;
    assert_eq!(first["apps"]["42"]["folderName"], json!("42"));
    assert!(!first["apps"]
        .as_object()
        .expect("the applications")
        .contains_key("7"));

    let second = target.catalogue(&second_token).await;
    assert_eq!(second["apps"]["7"]["folderName"], json!("7"));
    assert!(!second["apps"]
        .as_object()
        .expect("the applications")
        .contains_key("42"));
}

#[tokio::test]
async fn renews_the_session_that_the_original_refuses() {
    let original = Backend::start().await;
    let (access, refresh) = original.register().await;
    original.add_app(&access, "42").await;

    let test = TestRun::create("the-access-code-that-was-renewed-away", &refresh);
    let target = Backend::start().await;
    let token = target.adopt(&refresh).await;

    let outcome = run(&test.options(&original, &target))
        .await
        .expect("the tool runs");

    // The tool renewed the session and kept the renewed tokens in its own
    // document.
    assert!(outcome.renewed);
    assert_eq!(outcome.user_id, "1");
    let session: Value = serde_json::from_slice(
        &std::fs::read(test.settings.path().join("auth.json")).expect("read the session"),
    )
    .expect("parse the session");
    assert_ne!(
        session["accessCode"],
        json!("the-access-code-that-was-renewed-away")
    );
    let settings: Value =
        serde_json::from_slice(&std::fs::read(&test.settings_path).expect("read the settings"))
            .expect("parse the settings");
    assert_eq!(
        settings["root"]["accessCode"],
        json!("the-access-code-that-was-renewed-away")
    );

    // The catalogue of the account reached the per-user document anyway.
    assert_eq!(outcome.apps, 1);
    assert!(target
        .data_root()
        .join("users")
        .join("1")
        .join("apps.json")
        .is_file());

    // The backend serves the placed catalogue of the account.
    let catalogue = target.catalogue(&token).await;
    assert_eq!(catalogue["apps"]["42"]["folderName"], json!("42"));
}

#[tokio::test]
async fn falls_back_to_the_session_of_the_settings_of_efbx() {
    // The original backend refuses the sessions that it does not know, the
    // way the service of efbX does.
    let original = Backend::start_with_adopt_sessions(false).await;
    let (access, refresh) = original.register().await;
    original.add_app(&access, "13").await;

    // The document of the tool carries a session that the original backend
    // has renewed away, and the settings of the installed efbX carry the
    // newer one.
    let test = TestRun::create(&access, &refresh);
    let target = Backend::start().await;
    std::fs::write(
        test.settings.path().join("auth.json"),
        r#"{ "accessCode": "the-stale-access-code", "refreshToken": "the-stale-refresh-token" }"#,
    )
    .expect("write the session of the tool");

    let outcome = run(&test.options(&original, &target))
        .await
        .expect("the tool runs");

    // The tool adopted the newer session of the settings and kept it in its
    // own document.
    assert_eq!(outcome.apps, 1);
    let session: Value = serde_json::from_slice(
        &std::fs::read(test.settings.path().join("auth.json")).expect("read the session"),
    )
    .expect("parse the session");
    assert_eq!(session["accessCode"], json!(access));
}
