//! Integration coverage for the efbX account-session restoration flow.
//!
//! The tests drive the real Rust session client against a local mock of the
//! efbX backend and assert the persisted settings, the device identity file
//! and the authenticated application catalogue.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use openefb_server::{
    AccountSessionConfig, AccountSessionService, OriginConfig, OriginGroup, SessionError,
};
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
    requests: Arc<Mutex<Vec<String>>>,
}

impl MockBackend {
    async fn start(responses: Vec<(&'static str, &'static str, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the mock backend");
        let address = listener.local_addr().expect("mock backend address");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded_requests = Arc::clone(&requests);
        let handle = tokio::spawn(async move {
            for (expected_path, content_type, body) in responses {
                let (mut stream, _) = listener.accept().await.expect("mock request");
                let request = read_request(&mut stream).await;
                assert!(
                    request.starts_with(expected_path),
                    "unexpected request: {request}"
                );
                recorded_requests
                    .lock()
                    .expect("lock the recorded requests")
                    .push(request);
                write_response(&mut stream, content_type, &body).await;
            }
        });
        Self {
            address,
            handle,
            requests,
        }
    }

    fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .expect("lock the recorded requests")
            .clone()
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
    let mut header_end = None;
    let mut content_length = 0_usize;

    loop {
        if header_end.is_none() {
            let read = stream.read(&mut buffer).await.expect("read request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if let Some(position) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                let end = position + 4;
                let headers = String::from_utf8_lossy(&request[..position]);
                content_length = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or_default();
                header_end = Some(end);
            }
            continue;
        }

        let end = header_end.expect("the request header end");
        if request.len() >= end + content_length {
            break;
        }
        let read = stream.read(&mut buffer).await.expect("read request body");
        if read == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..read]);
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
    let mut origins = OriginConfig::default();
    let base = format!("http://{address}");
    origins
        .set(OriginGroup::AccountApi, Some(&base))
        .expect("configure the mock account API");
    origins
        .set(OriginGroup::AccountWeb, Some(&base))
        .expect("configure the mock account web origin");
    AccountSessionConfig {
        settings_path: directory.settings_path(),
        device_identity_path: directory.identity_path(),
        origins,
        time_zone: "UTC".to_owned(),
        device_identity: Some(INSTALLATION.to_owned()),
    }
}

#[tokio::test]
async fn disables_the_account_session_when_its_origin_is_missing() {
    let directory = TestDirectory::create();
    directory.write_settings(&json!({
        "root": { "accessCode": "stored-access-token" }
    }));

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the origin probe");
    let address = listener.local_addr().expect("origin probe address");
    let probe = tokio::spawn(async move {
        matches!(
            tokio::time::timeout(Duration::from_millis(200), listener.accept()).await,
            Ok(Ok(_))
        )
    });

    let mut origins = OriginConfig::default();
    origins
        .set(OriginGroup::AccountWeb, Some(&format!("http://{address}")))
        .expect("configure the unrelated account web origin");
    let service = AccountSessionService::new(AccountSessionConfig {
        settings_path: directory.settings_path(),
        device_identity_path: directory.identity_path(),
        origins,
        time_zone: "UTC".to_owned(),
        device_identity: Some(INSTALLATION.to_owned()),
    })
    .expect("service");

    let error = service
        .restore()
        .await
        .expect_err("the account session must be disabled");
    assert!(matches!(error, SessionError::AuthenticationUnavailable));
    let accepted = probe.await.expect("origin probe task");
    assert!(
        !accepted,
        "the missing account API origin must not fall back to another origin"
    );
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

    let requests = backend.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[0].starts_with("GET /auth/validate.php?"));
    assert!(requests[0].contains("code=stored-access-token"));
    assert!(requests[0].contains("timeZone=UTC"));
    assert!(requests[1].starts_with("POST /version/checkVersion.php?"));
    assert!(requests[1]
        .contains("macEnt=1111111111111111111111111111111111111111111111111111111111111111"));
    assert!(requests[1].contains("authorization: Bearer stored-access-token"));
    assert!(requests[1].ends_with("\r\n\r\n{}"));
    assert!(requests[2].starts_with("GET /php/getUserApps.php?"));
    assert!(requests[2].contains("dataUserID=5374"));
    assert!(requests[2].contains("stream=beta"));
    assert!(requests[2].contains("includeOrder=1"));
    assert!(requests[2].contains("authorization: Bearer stored-access-token"));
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

    let requests = backend.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[1].starts_with("POST /auth/refreshTokens.php"));
    assert!(requests[1].contains("content-type: application/x-www-form-urlencoded"));
    assert!(requests[1]
        .ends_with("\r\n\r\nrefresh_token=stored-refresh-token&access_token=expired-access-token"));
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
        Err(SessionError::AuthenticationUnavailable)
    ));
    handle.await.expect("mock backend task");
}
