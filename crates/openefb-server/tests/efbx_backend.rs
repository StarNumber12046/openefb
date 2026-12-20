//! The integration of the connector with the local backend of efbX.
//!
//! The tests drive the real Rust connector against the local backend and
//! they assert that one address replaces every address of efbX, so that the
//! client app switches to the backend without touching its routes.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use openefb_efbx_backend::{ServerConfig as BackendConfig, ServerHandle as BackendHandle};
use openefb_server::{
    spawn_server, AccountSessionConfig, AccountSessionService, ServerConfig, ServerHandle,
};
use serde_json::{json, Value};

static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// The identity of the installation that the tests use.
const INSTALLATION: &str = "1111111111111111111111111111111111111111111111111111111111111111";

/// The key of the encrypted application archives that the backend hands out.
const ARCHIVE_KEY: &str = "dGVzdC1hcmNoaXZlLWtleS1vZi10aGUtYmFja2VuZA==";

/// The folder that holds the documents of a test.
struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn create() -> Self {
        let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "openefb-efbx-backend-test-{}-{sequence}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create the test directory");
        Self { path }
    }

    fn settings_path(&self) -> PathBuf {
        self.path.join("Settings.json")
    }

    fn identity_path(&self) -> PathBuf {
        self.path.join("DeviceIdentity.json")
    }

    fn write_settings(&self, settings: &Value) {
        std::fs::write(
            self.settings_path(),
            serde_json::to_vec_pretty(settings).expect("serialize settings"),
        )
        .expect("write settings");
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The backend of efbX that the tests read.
struct Backend {
    address: SocketAddr,
    client: reqwest::Client,
    directory: TestDirectory,
    server: Option<BackendHandle>,
}

impl Backend {
    /// Starts the backend on a port of its own.
    async fn start() -> Self {
        Self::start_with_connector("http://localhost:35810").await
    }

    /// Starts the backend on a port of its own, with the address of the
    /// connector that the portal asks for the identity of the installation.
    async fn start_with_connector(connector_origin: &str) -> Self {
        Self::start_with_config(BackendConfig {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            data_root: std::path::PathBuf::new(),
            public_base: String::new(),
            connector_origin: connector_origin.to_owned(),
            aes_code: Some(ARCHIVE_KEY.to_owned()),
            adopt_sessions: true,
        })
        .await
    }

    /// Starts the backend with the configuration that the caller names.
    async fn start_with_config(config: BackendConfig) -> Self {
        let directory = TestDirectory::create();
        let config = BackendConfig {
            data_root: directory.path.clone(),
            ..config
        };
        let server = BackendHandle::start(config)
            .await
            .expect("the backend starts");
        let address = server.local_addr;
        Self {
            address,
            client: reqwest::Client::builder()
                .build()
                .expect("the client of the test"),
            directory,
            server: Some(server),
        }
    }

    /// The address of the backend.
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    /// Writes an asset of the backend.
    fn write_asset(&self, relative: &str, document: &Value) {
        let path = self.directory.path.join("assets").join(relative);
        std::fs::create_dir_all(path.parent().expect("the folder of the asset"))
            .expect("create the folder of the asset");
        std::fs::write(
            path,
            serde_json::to_vec(document).expect("serialize the asset"),
        )
        .expect("write the asset");
    }

    /// Registers an account and answers the access code and the refresh
    /// token of the account.
    async fn register(&self) -> (String, String) {
        self.register_with_identity(Some(INSTALLATION)).await
    }

    /// Registers an account, with the identity of the installation when the
    /// caller names it.
    async fn register_with_identity(&self, identity: Option<&str>) -> (String, String) {
        let mut body = json!({
            "username": "Pilot",
            "email": "pilot@example.com",
        });
        if let Some(identity) = identity {
            body["deviceIdentity"] = json!(identity);
        }
        let response = self
            .client
            .post(self.url("/account/register"))
            .json(&body)
            .send()
            .await
            .expect("the request of the registration");
        assert_eq!(response.status(), 200);
        let answer: Value = response
            .json()
            .await
            .expect("the answer of the registration");
        let access = answer["accessCode"]
            .as_str()
            .expect("the access code of the account")
            .to_owned();
        let refresh = answer["refreshToken"]
            .as_str()
            .expect("the refresh token of the account")
            .to_owned();
        (access, refresh)
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
    }
}

/// The configuration of the session that reads the local backend.
fn session_config(directory: &TestDirectory, address: SocketAddr) -> AccountSessionConfig {
    AccountSessionConfig {
        settings_path: directory.settings_path(),
        device_identity_path: directory.identity_path(),
        validate_url: format!("http://{address}/auth/validate.php"),
        refresh_url: format!("http://{address}/auth/refreshTokens.php"),
        app_stream_url: format!("http://{address}/version/checkVersion.php"),
        app_catalogue_url: format!("http://{address}/php/getUserApps.php"),
        time_zone: "UTC".to_owned(),
        device_identity: Some(INSTALLATION.to_owned()),
    }
}

/// A frontend that serves the page that carries the token of the shell.
struct TestFrontend {
    base: PathBuf,
    root: PathBuf,
}

impl TestFrontend {
    fn create() -> Self {
        let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before the Unix epoch")
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "openefb-efbx-frontend-test-{}-{sequence}-{nanos}",
            std::process::id()
        ));
        let root = base.join("efbFiles");
        std::fs::create_dir_all(&root).expect("create the test frontend root");
        std::fs::write(root.join("index.html"), "<html>shell</html>")
            .expect("write the page of the frontend");
        Self { base, root }
    }

    /// Creates a frontend whose `js` application is an encrypted archive.
    fn with_encrypted_js(key: &[u8]) -> Self {
        let frontend = Self::create();
        let source = frontend.base.join("js-source");
        std::fs::create_dir_all(&source).expect("create the source of the archive");
        std::fs::write(source.join("common.js"), "archive-common-js")
            .expect("write the asset of the archive");
        let archive = openefb_appbin::pack_dir(&source, key).expect("pack the js archive");
        let app_dir = frontend.root.join("js");
        std::fs::create_dir_all(&app_dir).expect("create the js application");
        std::fs::write(app_dir.join("app.bin"), archive).expect("write the encrypted archive");
        frontend
    }
}

impl Drop for TestFrontend {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Starts the connector on a port of its own.
///
/// The connector builds a runtime of its own, so it may not start inside the
/// runtime of a test.
fn start_connector(frontend: &TestFrontend) -> ServerHandle {
    spawn_server(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().expect("valid test address"),
        app_name: "OpenEFB Test",
        app_version: "test-version",
        frontend_root: Some(frontend.root.clone()),
    })
    .expect("start the connector")
}

/// Writes a request and reads the answer of the connector.
fn http_post(address: SocketAddr, path: &str, token: &str, body: &str) -> (u16, String) {
    use std::io::{Read, Write};

    let mut stream = std::net::TcpStream::connect(address).expect("connect to the connector");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set the read timeout");
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\
         X-EFBX-Access: {token}\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .expect("write the request");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).expect("read the answer");
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_owned())
        .unwrap_or_default();
    (status, body)
}

/// Reads an asset of the frontend, the way the browser does.
fn http_get(address: SocketAddr, path: &str) -> (u16, Vec<u8>) {
    use std::io::{Read, Write};

    let mut stream = std::net::TcpStream::connect(address).expect("connect to the connector");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set the read timeout");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )
    .expect("write the request");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).expect("read the answer");

    let header_end = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
        .unwrap_or(response.len());
    let status = String::from_utf8_lossy(&response[..header_end])
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    (status, response[header_end..].to_vec())
}

/// The token of the shell of the connector.
///
/// The original writes the token of the shell into the page of the frontend,
/// so the test reads it from the page.
fn shell_token(server: &ServerHandle) -> String {
    use std::io::{Read, Write};

    server.bind_account("12345").expect("bind the test account");
    let mut stream =
        std::net::TcpStream::connect(server.local_addr).expect("connect to the connector");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set the read timeout");
    write!(
        stream,
        "GET / HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        server.local_addr
    )
    .expect("write the request");
    let mut response = Vec::new();
    stream.read_to_end(&mut response).expect("read the answer");
    let body = String::from_utf8_lossy(&response).into_owned();
    let marker = "const token = \"";
    let start = body.find(marker).expect("the marker of the token") + marker.len();
    let end = body[start..].find('"').expect("the end of the token") + start;
    body[start..end].to_owned()
}

/// The runtime that the tests drive the backend with.
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime of the test")
}

#[test]
fn restores_the_session_of_the_account_from_the_local_backend() {
    let runtime = runtime();
    let backend = runtime.block_on(Backend::start());
    let directory = TestDirectory::create();
    let (access, refresh) = runtime.block_on(backend.register());

    directory.write_settings(&json!({
        "root": {
            "accessCode": access,
            "refreshToken": refresh,
        }
    }));

    let service = AccountSessionService::new(session_config(&directory, backend.address))
        .expect("the service of the session");
    let session = runtime
        .block_on(service.restore())
        .expect("restore the session");
    assert_eq!(session.username, "Pilot");
    assert_eq!(session.email, "pilot@example.com");
    assert_eq!(session.access_token, access);
    assert!(!session.user_id.is_empty());

    // The identity of the installation is the one that the portal of the
    // account bound to the account.
    let identity: Value = serde_json::from_slice(
        &std::fs::read(directory.identity_path()).expect("read the device identity"),
    )
    .expect("parse the device identity");
    assert_eq!(identity["identity"], INSTALLATION);
}

#[test]
fn serves_the_encrypted_assets_of_a_backend_token_without_a_bound_identity() {
    let runtime = runtime();
    let key = [0x42_u8; 32];
    let archive_key = base64::engine::general_purpose::STANDARD.encode(key);
    let frontend = TestFrontend::with_encrypted_js(&key);
    let mut connector = start_connector(&frontend);

    // The connector has not published an identity yet, so the account that
    // the backend issues has none bound to it.
    connector.set_device_identity("");
    let backend = runtime.block_on(Backend::start_with_config(BackendConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        data_root: PathBuf::new(),
        public_base: String::new(),
        connector_origin: format!("http://{}", connector.local_addr),
        aes_code: Some(archive_key.clone()),
        adopt_sessions: true,
    }));
    let (access, refresh) = runtime.block_on(backend.register_with_identity(None));

    // The connector now knows the identity of the installation. The client
    // validates the token without naming an identity, as it does at startup.
    connector.set_device_identity(INSTALLATION);
    let directory = TestDirectory::create();
    directory.write_settings(&json!({
        "root": {
            "accessCode": access,
            "refreshToken": refresh,
        }
    }));
    let service = AccountSessionService::new(session_config(&directory, backend.address))
        .expect("the service of the session");
    let session = runtime
        .block_on(service.restore())
        .expect("restore the session of the backend token");
    assert_eq!(session.device_identity, INSTALLATION);
    connector
        .apply_session(&session, &[])
        .expect("apply the restored session");

    // The key of the session unlocks the archive, so the browser reads the
    // script instead of receiving a 404 for every asset of the frontend.
    let (status, body) = http_get(connector.local_addr, "/js/common.js");
    assert_eq!(status, 200);
    assert_eq!(body, b"archive-common-js");

    connector.shutdown();
}

#[test]
fn reads_the_catalogue_of_the_account_from_the_local_backend() {
    let runtime = runtime();
    let backend = runtime.block_on(Backend::start());
    let directory = TestDirectory::create();
    let (access, refresh) = runtime.block_on(backend.register());

    // The account owns one application, so the catalogue of the account is
    // not empty.
    let response = runtime
        .block_on(
            backend
                .client
                .post(backend.url("/apps/addUserApp.php?stream=public"))
                .bearer_auth(&access)
                .json(&json!({ "appID": "42" }))
                .send(),
        )
        .expect("the request of the test");
    assert_eq!(response.status(), 200);

    directory.write_settings(&json!({
        "root": {
            "accessCode": access,
            "refreshToken": refresh,
        }
    }));

    let service = AccountSessionService::new(session_config(&directory, backend.address))
        .expect("the service of the session");
    let session = runtime
        .block_on(service.restore())
        .expect("restore the session");
    let catalogue = runtime
        .block_on(service.load_catalogue(&session))
        .expect("load the catalogue");
    assert_eq!(catalogue.len(), 1);
    assert_eq!(catalogue[0].id, "42");
    assert_eq!(catalogue[0].folder_name, "42");
}

#[test]
fn renews_the_session_of_the_account_with_the_local_backend() {
    let runtime = runtime();
    let backend = runtime.block_on(Backend::start());
    let directory = TestDirectory::create();
    let (_access, refresh) = runtime.block_on(backend.register());

    directory.write_settings(&json!({
        "root": {
            "accessCode": "expired-access-code",
            "refreshToken": refresh,
        }
    }));

    let service = AccountSessionService::new(session_config(&directory, backend.address))
        .expect("the service of the session");
    let session = runtime
        .block_on(service.restore())
        .expect("restore the session");
    assert_ne!(session.access_token, "expired-access-code");
}

#[test]
fn binds_the_account_to_the_installation_that_the_connector_publishes() {
    let runtime = runtime();
    let frontend = TestFrontend::create();
    let mut server = start_connector(&frontend);
    let directory = TestDirectory::create();

    // The service of the session owns the identity of the installation, and
    // the connector publishes it to the portal of the account.
    let service = AccountSessionService::new(session_config(&directory, server.local_addr))
        .expect("the service of the session");
    server.set_session_service(std::sync::Arc::new(service));

    let backend = runtime.block_on(Backend::start_with_connector(&format!(
        "http://{}",
        server.local_addr
    )));

    // The browser may not deliver the identity of the installation, so the
    // backend asks the connector for it.
    let (access, _refresh) = runtime.block_on(backend.register_with_identity(None));

    let response = runtime
        .block_on(
            backend
                .client
                .get(backend.url(&format!("/auth/validate.php?code={access}")))
                .send(),
        )
        .expect("the request of the test");
    assert_eq!(response.status(), 200);

    let answer: Value = runtime
        .block_on(response.json())
        .expect("the answer of the validation");
    assert_eq!(answer["status"], json!("valid"));
    assert_eq!(answer["macRet"], json!(INSTALLATION));
    assert_eq!(answer["useremail"], json!("pilot@example.com"));

    server.shutdown();
}

#[test]
fn restores_the_session_that_the_installation_kept_of_the_original_backend() {
    let runtime = runtime();
    let frontend = TestFrontend::create();
    let mut server = start_connector(&frontend);
    let directory = TestDirectory::create();

    // The service of the session owns the identity of the installation.
    let service = AccountSessionService::new(session_config(&directory, server.local_addr))
        .expect("the service of the session");
    server.set_session_service(std::sync::Arc::new(service));

    let backend = runtime.block_on(Backend::start_with_connector(&format!(
        "http://{}",
        server.local_addr
    )));

    // The installation keeps the session of the original backend, and the
    // local backend has never seen it.
    directory.write_settings(&json!({
        "root": {
            "accessCode": "the-access-code-of-the-original-backend",
            "refreshToken": "the-refresh-token-of-the-original-backend",
        }
    }));

    let service = AccountSessionService::new(session_config(&directory, backend.address))
        .expect("the service of the session");
    let session = runtime
        .block_on(service.restore())
        .expect("the local backend adopts the session of the installation");
    assert_eq!(session.username, "Pilot");
    assert!(!session.access_token.is_empty());
    assert_ne!(
        session.access_token,
        "the-access-code-of-the-original-backend"
    );
    assert_eq!(session.device_identity, INSTALLATION);

    // The adopted session carries the key of the archives, so the client app
    // reads the archives that are already installed.
    assert_eq!(session.aes_key_base64.as_deref(), Some(ARCHIVE_KEY));

    // The session survives a restart of the connector, because the backend
    // keeps the account.
    let service = AccountSessionService::new(session_config(&directory, backend.address))
        .expect("the service of the session");
    let session = runtime
        .block_on(service.restore())
        .expect("the adopted session is kept");
    assert_eq!(session.device_identity, INSTALLATION);

    server.shutdown();
}

#[test]
fn switches_every_service_of_efbx_to_the_local_backend() {
    let runtime = runtime();
    let backend = runtime.block_on(Backend::start());
    // The backend holds the weather of one airport, so the answer of the
    // relay names it and proves that the relay reached the local backend.
    backend.write_asset("weather/EGLL.json", &json!({ "temp": 12 }));
    let frontend = TestFrontend::create();
    let mut server = start_connector(&frontend);
    let token = shell_token(&server);

    // One address replaces every address of efbX.
    server.set_efbx_origin(Some(format!("http://{}/", backend.address)));

    // The connector relays the weather of the airports to the service of the
    // weather of efbX, which now lives on the local backend.
    let (status, body) = http_post(
        server.local_addr,
        "/efbx/weather/metar",
        &token,
        "dataICAO=EGLL",
    );
    assert_eq!(status, 200, "the answer of the relay: {body}");
    let answer: Value = serde_json::from_str(&body).expect("the answer of the relay");
    assert_eq!(answer["EGLL"]["temp"], json!(12));

    server.shutdown();
}

#[test]
fn keeps_the_path_of_every_service_of_efbx() {
    let runtime = runtime();
    let backend = runtime.block_on(Backend::start());
    let frontend = TestFrontend::create();
    let mut server = start_connector(&frontend);

    server.set_efbx_origin(Some(format!("http://{}/", backend.address)));

    // The catalogue of the account lives on the path that the service of
    // efbX uses, so the backend answers it without another address.
    let response = runtime
        .block_on(
            backend
                .client
                .get(backend.url("/php/getUserApps.php?dataUserID=1&stream=public"))
                .send(),
        )
        .expect("the request of the test");
    assert_eq!(response.status(), 401);

    server.shutdown();
}
