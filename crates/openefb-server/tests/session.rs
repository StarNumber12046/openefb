//! Integration coverage for the efbX account-session restoration flow.
//!
//! The tests drive the real Rust session client against a local mock of the
//! efbX backend and assert the persisted settings, the device identity file
//! and the authenticated application catalogue.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use openefb_server::{AccountSessionConfig, AccountSessionService, SessionError};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(0);

const INSTALLATION: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const OTHER_IDENTITY: &str = "2222222222222222222222222222222222222222222222222222222222222222";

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
            "openefb-session-test-{}-{sequence}-{nanos}",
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

    fn read_settings(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.settings_path()).expect("read settings"))
            .expect("parse settings")
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A tiny HTTP/1.1 mock server that answers one request per connection.
struct MockBackend {
    address: std::net::SocketAddr,
    handle: tokio::task::JoinHandle<()>,
}

impl MockBackend {
    async fn start(responses: Vec<(&'static str, &'static str, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the mock backend");
        let address = listener.local_addr().expect("mock backend address");
        let handle = tokio::spawn(async move {
            for (expected_path, content_type, body) in responses {
                let (mut stream, _) = listener.accept().await.expect("mock request");
                let request = read_request(&mut stream).await;
                assert!(
                    request.starts_with(expected_path),
                    "unexpected request: {request}"
                );
                write_response(&mut stream, content_type, &body).await;
            }
        });
        Self { address, handle }
    }

    async fn finish(self) {
        self.handle.await.expect("mock backend task");
    }
}

async fn read_request<S>(stream: &mut S) -> String
where
    S: tokio::io::AsyncRead + Unpin,
{
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    loop {
        let read = stream.read(&mut buffer).await.expect("read request");
        if read == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..read]);
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    String::from_utf8_lossy(&request).into_owned()
}

async fn write_response<S>(stream: &mut S, content_type: &str, body: &str)
where
    S: tokio::io::AsyncWrite + Unpin,
{
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .expect("write response");
    stream.shutdown().await.expect("close response");
}

fn config(directory: &TestDirectory, address: std::net::SocketAddr) -> AccountSessionConfig {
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

#[tokio::test]
async fn restores_a_valid_session_and_persists_the_local_state() {
    let directory = TestDirectory::create();
    directory.write_settings(&json!({
        "root": {
            "accessCode": "stored-access-token",
            "refreshToken": "stored-refresh-token",
            "loggedInUserID": "5374"
        }
    }));

    let backend = MockBackend::start(vec![
        (
            "GET /auth/validate.php",
            "application/json",
            json!({
                "status": "valid",
                "macRet": INSTALLATION,
                "aesCode": "YXJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXoxMjM0NTY=",
                "userId": "5374",
                "username": "Pilot",
                "useremail": "pilot@example.com",
                "userFirst": "Pat",
                "userLast": "Pilot",
                "isPremium": "1",
                "isFounder": true
            })
            .to_string(),
        ),
        (
            "POST /version/checkVersion.php",
            "application/json",
            json!({
                "success": true,
                "deviceKnown": true,
                "userGroup": 1
            })
            .to_string(),
        ),
        (
            "GET /php/getUserApps.php",
            "application/json",
            json!({
                "apps": {
                    "42": { "folderName": "eBrief" }
                },
                "appOrder": ["42"]
            })
            .to_string(),
        ),
    ])
    .await;

    let service = AccountSessionService::new(config(&directory, backend.address)).expect("service");
    let session = service.restore().await.expect("restore the session");
    assert_eq!(session.user_id, "5374");
    assert_eq!(session.access_token, "stored-access-token");
    assert_eq!(session.username, "Pilot");
    assert_eq!(session.email, "pilot@example.com");
    assert_eq!(session.first_name, "Pat");
    assert!(session.premium);
    assert!(session.founder);
    assert!(!session.developer);
    assert_eq!(
        session.aes_key_base64.as_deref(),
        Some("YXJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXoxMjM0NTY=")
    );

    let catalogue = service
        .load_catalogue(&session)
        .await
        .expect("load the catalogue");
    assert_eq!(catalogue.len(), 1);
    assert_eq!(catalogue[0].id, "42");
    assert_eq!(catalogue[0].folder_name, "eBrief");
    backend.finish().await;

    let settings = directory.read_settings();
    assert_eq!(settings["root"]["loggedInUserID"], "5374");
    assert_eq!(settings["5374"]["index"]["userID"], "5374");
    assert_eq!(settings["5374"]["index"]["username"], "Pilot");
    assert_eq!(settings["5374"]["index"]["email"], "pilot@example.com");
    assert_eq!(settings["5374"]["index"]["userFirst"], "Pat");
    assert_eq!(settings["5374"]["index"]["userLast"], "Pilot");
    assert_eq!(settings["5374"]["index"]["isFounder"], true);

    let identity: Value = serde_json::from_slice(
        &std::fs::read(directory.identity_path()).expect("read the device identity"),
    )
    .expect("parse the device identity");
    assert_eq!(identity["installation"], INSTALLATION);
    assert_eq!(identity["identity"], INSTALLATION);
}

#[tokio::test]
async fn refreshes_a_rejected_access_token_and_stores_the_rotation() {
    let directory = TestDirectory::create();
    directory.write_settings(&json!({
        "root": {
            "accessCode": "expired-access-token",
            "refreshToken": "stored-refresh-token"
        }
    }));

    let backend = MockBackend::start(vec![
        (
            "GET /auth/validate.php",
            "application/json",
            json!({ "status": "invalid" }).to_string(),
        ),
        (
            "POST /auth/refreshTokens.php",
            "application/json",
            json!({
                "token": "fresh-access-token",
                "refresh_token": "rotated-refresh-token"
            })
            .to_string(),
        ),
        (
            "GET /auth/validate.php",
            "application/json",
            json!({
                "status": "valid",
                "macRet": INSTALLATION,
                "aesCode": "YXJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXoxMjM0NTY=",
                "userId": "5374"
            })
            .to_string(),
        ),
    ])
    .await;

    let service = AccountSessionService::new(config(&directory, backend.address)).expect("service");
    let session = service.restore().await.expect("restore the session");
    assert_eq!(session.access_token, "fresh-access-token");
    backend.finish().await;

    let settings = directory.read_settings();
    assert_eq!(settings["root"]["accessCode"], "fresh-access-token");
    assert_eq!(settings["root"]["refreshToken"], "rotated-refresh-token");
    assert_eq!(settings["root"]["temp_refreshToken"], "");
}

#[tokio::test]
async fn reports_a_missing_session_when_the_refresh_token_is_rejected() {
    let directory = TestDirectory::create();
    directory.write_settings(&json!({
        "root": {
            "accessCode": "expired-access-token",
            "refreshToken": "stored-refresh-token"
        }
    }));

    let backend = MockBackend::start(vec![
        (
            "GET /auth/validate.php",
            "application/json",
            json!({ "status": "invalid" }).to_string(),
        ),
        (
            "POST /auth/refreshTokens.php",
            "text/plain",
            "invalid".to_owned(),
        ),
    ])
    .await;

    let service = AccountSessionService::new(config(&directory, backend.address)).expect("service");
    let error = service
        .restore()
        .await
        .expect_err("the session is not restored");
    assert!(matches!(error, SessionError::SignInRequired));
    backend.finish().await;
}

#[tokio::test]
async fn refuses_a_device_identity_owned_by_another_installation() {
    let directory = TestDirectory::create();
    directory.write_settings(&json!({
        "root": { "accessCode": "stored-access-token" }
    }));

    let backend = MockBackend::start(vec![(
        "GET /auth/validate.php",
        "application/json",
        json!({
            "status": "valid",
            "macRet": OTHER_IDENTITY,
            "userId": "5374"
        })
        .to_string(),
    )])
    .await;

    let service = AccountSessionService::new(config(&directory, backend.address)).expect("service");
    let error = service
        .restore()
        .await
        .expect_err("the device identity is rejected");
    assert!(matches!(error, SessionError::DeviceMismatch));
    backend.finish().await;

    assert!(!Path::new(&directory.identity_path()).exists());
}

#[tokio::test]
async fn does_not_use_a_temporary_refresh_token_for_a_persistent_rotation() {
    let directory = TestDirectory::create();
    directory.write_settings(&json!({
        "root": {
            "accessCode": "expired-access-token",
            "temp_refreshToken": "temporary-refresh-token"
        }
    }));

    let backend = MockBackend::start(vec![
        (
            "GET /auth/validate.php",
            "application/json",
            json!({ "status": "invalid" }).to_string(),
        ),
        (
            "POST /auth/refreshTokens.php",
            "application/json",
            json!({
                "token": "fresh-access-token",
                "refresh_token": "rotated-refresh-token"
            })
            .to_string(),
        ),
        (
            "GET /auth/validate.php",
            "application/json",
            json!({
                "status": "valid",
                "macRet": INSTALLATION,
                "userId": "5374"
            })
            .to_string(),
        ),
    ])
    .await;

    let service = AccountSessionService::new(config(&directory, backend.address)).expect("service");
    service.restore().await.expect("restore the session");
    backend.finish().await;

    let settings = directory.read_settings();
    assert_eq!(settings["root"]["accessCode"], "fresh-access-token");
    assert_eq!(settings["root"]["temp_refreshToken"], "");
    assert!(settings["root"].get("refreshToken").is_none());
}

/// Live check against the installed efbX backend.
///
/// The test is ignored by default because it needs the installed efbX
/// account and network access. It works on a copy of the installed settings
/// file and never prints credentials.
#[tokio::test]
#[ignore = "requires the installed efbX account and network access"]
async fn restores_the_installed_efbx_session() {
    let directory = TestDirectory::create();
    let installed = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .expect("APPDATA")
        .join("efbX")
        .join("Settings.json");
    std::fs::copy(&installed, directory.settings_path()).expect("copy the installed efbX settings");

    let configuration = AccountSessionConfig {
        settings_path: directory.settings_path(),
        ..AccountSessionConfig::default()
    };

    let service = AccountSessionService::new(configuration).expect("session service");
    let session = service
        .restore()
        .await
        .expect("restore the installed efbX session");
    assert!(!session.user_id.is_empty());
    assert!(session.aes_key_base64.is_some());
    assert_eq!(
        session.device_identity.len(),
        64,
        "the device identity must be a SHA-256 value"
    );

    let catalogue = service
        .load_catalogue(&session)
        .await
        .expect("load the installed application catalogue");
    assert!(!catalogue.is_empty());
}

#[tokio::test]
async fn waits_for_the_backend_without_hanging_the_shell() {
    let directory = TestDirectory::create();
    directory.write_settings(&json!({
        "root": { "accessCode": "stored-access-token" }
    }));

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the mock backend");
    let address = listener.local_addr().expect("mock backend address");
    let handle = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("mock request");
        let _ = read_request(&mut stream).await;
        // Drop the connection without answering.
    });

    let service = AccountSessionService::new(config(&directory, address)).expect("service");
    let result = tokio::time::timeout(Duration::from_secs(5), service.restore()).await;
    assert!(result.is_ok(), "the session request did not complete");
    assert!(matches!(
        result.expect("session result"),
        Err(SessionError::Http(_)) | Err(SessionError::AuthenticationUnavailable)
    ));
    handle.await.expect("mock backend task");
}
