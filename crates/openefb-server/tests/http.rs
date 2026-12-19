use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use openefb_server::{
    spawn_server, AppCatalogueEntry, AuthenticatedSession, Location, ServerConfig, SimState,
};
use sha2::{Digest, Sha256};
use zip::{write::SimpleFileOptions, ZipWriter};

static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
struct HttpResponse {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl HttpResponse {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.lines().skip(1).find_map(|line| {
            let (header_name, value) = line.split_once(':')?;
            header_name
                .eq_ignore_ascii_case(name)
                .then_some(value.trim())
        })
    }
}

struct TestFrontend {
    base: PathBuf,
    root: PathBuf,
}

fn test_archive_key() -> [u8; 32] {
    [0x42; 32]
}

/// The key the original connector uses for the navigation pack.
const NAV_PACK_KEY: &str = "Bh42ehkoQ+vByinZWHByaMx9fo8/7ar33xWOqLb/E+Q=";

/// Builds a navigation pack that holds one encrypted archive.
fn test_nav_pack(plaintext: &[u8]) -> Vec<u8> {
    use aes_gcm::aead::{Aead, Payload};
    use aes_gcm::{Aes256Gcm, KeyInit, Nonce};

    let key = BASE64.decode(NAV_PACK_KEY).expect("the navigation key");
    let cipher = Aes256Gcm::new_from_slice(&key).expect("a navigation cipher");
    let nonce_prefix = [9_u8, 8, 7, 6, 5, 4, 3, 2];

    let archives = serde_json::json!({
        "version": 1,
        "chunkSize": 65536,
        "noncePrefix": BASE64.encode(nonce_prefix),
        "archives": {
            "navaids": {
                "offset": 4096,
                "size": plaintext.len(),
                "firstChunk": 0,
                "chunkCount": plaintext.len().div_ceil(65536),
            }
        }
    })
    .to_string();

    let mut pack = vec![0_u8; 4096];
    pack[..8].copy_from_slice(b"EFBNAV01");
    pack[8..12].copy_from_slice(&(archives.len() as i32).to_le_bytes());
    pack[12..12 + archives.len()].copy_from_slice(archives.as_bytes());

    let mut offset = 0_usize;
    let mut global_chunk = 0_i64;
    while offset < plaintext.len() {
        let end = (offset + 65536).min(plaintext.len());
        let mut nonce = [0_u8; 12];
        nonce[..8].copy_from_slice(&nonce_prefix);
        nonce[8..].copy_from_slice(&(global_chunk as u32).to_be_bytes());
        let associated_data = format!("navaids:{}:{}", global_chunk, plaintext.len()).into_bytes();
        let encrypted = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &plaintext[offset..end],
                    aad: &associated_data,
                },
            )
            .expect("an encrypted navigation chunk");
        pack.extend_from_slice(&encrypted);
        offset = end;
        global_chunk += 1;
    }

    pack
}

fn test_archive_key_base64() -> String {
    BASE64.encode(test_archive_key())
}

fn encrypted_test_archive() -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("index.html", SimpleFileOptions::default())
        .expect("start index.html");
    writer
        .write_all(b"<html><head><title>archive</title></head></html>")
        .expect("write index.html");
    writer
        .start_file("common.js", SimpleFileOptions::default())
        .expect("start common.js");
    writer
        .write_all(b"archive-common-js")
        .expect("write common.js");
    writer
        .start_file("Assets/Widget.js", SimpleFileOptions::default())
        .expect("start widget.js");
    writer
        .write_all(b"archive-widget-js")
        .expect("write widget.js");
    let archive = writer
        .finish()
        .expect("finish the test ZIP archive")
        .into_inner();

    let key = test_archive_key();
    let iv = [0_u8; 16];
    let encryptor = cbc::Encryptor::<aes::Aes256>::new_from_slices(&key, &iv)
        .expect("valid AES-256 key and IV");
    let mut buffer = vec![0_u8; archive.len() + 16];
    buffer[..archive.len()].copy_from_slice(&archive);
    encryptor
        .encrypt_padded_mut::<Pkcs7>(&mut buffer, archive.len())
        .expect("encrypt the test archive")
        .to_vec()
}

impl TestFrontend {
    fn create() -> Self {
        let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before the Unix epoch")
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "openefb-static-test-{}-{sequence}-{timestamp}",
            std::process::id()
        ));
        let root = base.join("efbFiles");
        fs::create_dir_all(root.join("img")).expect("create the test frontend root");
        fs::create_dir_all(root.join("js")).expect("create the test application directory");
        fs::create_dir_all(root.join("eBrief")).expect("create the test catalogue app directory");
        fs::create_dir_all(root.join("mystery")).expect("create the test unknown app directory");
        fs::write(root.join("index.html"), "<html>shell</html>").expect("write index.html");
        fs::write(root.join("index_login.html"), "<html>login</html>")
            .expect("write index_login.html");
        fs::write(root.join("site.css"), "body { color: white; }").expect("write site.css");
        fs::write(root.join("asset.txt"), "0123456789").expect("write asset.txt");
        fs::write(root.join("img").join("logo.svg"), "<svg/>").expect("write logo.svg");
        fs::write(root.join("js").join("common.js"), "disk-common-js")
            .expect("write the disk application file");
        fs::write(
            root.join("eBrief").join("index.html"),
            "<html><head><title>brief</title></head></html>",
        )
        .expect("write the catalogue application HTML");
        fs::write(
            root.join("mystery").join("index.html"),
            "<html><head><title>mystery</title></head></html>",
        )
        .expect("write the unknown application HTML");
        fs::write(root.join("js").join("app.bin"), encrypted_test_archive())
            .expect("write the encrypted application archive");
        fs::write(base.join("secret.txt"), "secret").expect("write a file outside the root");

        Self { base, root }
    }

    fn start(&self) -> openefb_server::ServerHandle {
        spawn_server(ServerConfig {
            bind_addr: "127.0.0.1:0".parse().expect("valid test address"),
            app_name: "OpenEFB Test",
            app_version: "test-version",
            frontend_root: Some(self.root.clone()),
        })
        .expect("start test server")
    }
}

impl Drop for TestFrontend {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn http_request(
    address: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> HttpResponse {
    let mut stream = TcpStream::connect(address).expect("connect to OpenEFB server");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: {address}\r\n").expect("write request");
    write!(stream, "Connection: close\r\n").expect("write request headers");
    for (name, value) in headers {
        write!(stream, "{name}: {value}\r\n").expect("write request header");
    }
    write!(stream, "\r\n").expect("finish request headers");

    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .expect("read HTTP response");
    parse_response(response)
}

fn http_get(address: SocketAddr, path: &str) -> HttpResponse {
    http_request(address, "GET", path, &[])
}

fn read_http_response(stream: &mut TcpStream) -> Vec<u8> {
    let mut response = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut expected_len: Option<usize> = None;
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                response.extend_from_slice(&buffer[..n]);
                if expected_len.is_none() {
                    if let Some(separator) =
                        response.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        let headers = String::from_utf8_lossy(&response[..separator]);
                        let content_length = headers.lines().skip(1).find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        });
                        if let Some(length) = content_length {
                            expected_len = Some(separator + 4 + length);
                        }
                    }
                }
                if let Some(total) = expected_len {
                    if response.len() >= total {
                        break;
                    }
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::ConnectionReset
                ) && expected_len.is_some_and(|total| response.len() >= total) =>
            {
                break;
            }
            Err(error) => panic!("read HTTP response: {error:?}"),
        }
    }
    response
}

fn http_post(
    address: SocketAddr,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> HttpResponse {
    let mut stream = TcpStream::connect(address).expect("connect to OpenEFB server");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    let mut request = Vec::new();
    write!(request, "POST {path} HTTP/1.1\r\nHost: {address}\r\n").expect("write request");
    write!(request, "Connection: close\r\n").expect("write request headers");
    for (name, value) in headers {
        write!(request, "{name}: {value}\r\n").expect("write request header");
    }
    write!(request, "Content-Length: {}\r\n\r\n", body.len()).expect("write content length");
    request.extend_from_slice(body);
    stream.write_all(&request).expect("write request");

    parse_response(read_http_response(&mut stream))
}

fn bootstrap_token(response: &HttpResponse) -> String {
    let body = String::from_utf8_lossy(&response.body);
    let marker = "const token = \"";
    let start = body.find(marker).expect("bootstrap token marker") + marker.len();
    let end = body[start..].find('"').expect("bootstrap token terminator") + start;
    body[start..end].to_owned()
}

fn response_cookie(response: &HttpResponse, name: &str) -> String {
    let cookie = response.header("set-cookie").expect("response cookie");
    cookie
        .split(';')
        .find_map(|value| {
            let (key, value) = value.trim().split_once('=')?;
            key.eq_ignore_ascii_case(name).then(|| value.to_owned())
        })
        .expect("named response cookie")
}

fn parse_response(response: Vec<u8>) -> HttpResponse {
    let separator = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("HTTP response headers");
    let headers = String::from_utf8_lossy(&response[..separator]).into_owned();
    let body = response[separator + 4..].to_vec();
    let status_line = headers.lines().next().expect("HTTP status line");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .expect("HTTP status code")
        .parse::<u16>()
        .expect("numeric HTTP status code");

    HttpResponse {
        status,
        headers,
        body,
    }
}

#[test]
fn enforces_the_original_frontend_api_access_contract() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);
    assert!(token.starts_with("shell."));
    assert_eq!(token.len(), "shell.".len() + 64);
    let resources = response_cookie(&index, "EFBX-Resources");
    assert!(resources.starts_with("resources."));

    let missing = http_request(server.local_addr, "GET", "/efbx/charts", &[]);
    assert_eq!(missing.status, 403);
    assert_eq!(missing.header("cache-control"), Some("no-store"));
    assert_eq!(missing.header("x-efbx-access-error"), Some("missing_token"));
    assert_eq!(
        missing.body,
        br#"{"success":false,"error":"access_denied"}"#
    );

    let invalid = http_request(
        server.local_addr,
        "GET",
        "/efbx/charts",
        &[("X-EFBX-Access", "shell.invalid")],
    );
    assert_eq!(invalid.status, 403);
    assert_eq!(
        invalid.header("x-efbx-access-error"),
        Some("expired_or_invalid_token")
    );

    let unknown_route = http_request(
        server.local_addr,
        "GET",
        "/efbx/not-registered",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(unknown_route.status, 403);
    assert_eq!(
        unknown_route.header("x-efbx-access-error"),
        Some("page_not_allowed")
    );

    let cross_origin = http_request(
        server.local_addr,
        "GET",
        "/efbx/charts",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", "https://example.invalid"),
        ],
    );
    assert_eq!(cross_origin.status, 403);
    assert_eq!(
        cross_origin.header("x-efbx-access-error"),
        Some("cross_origin")
    );

    // The original answers the charts with the failure of the signed-in user,
    // because it needs the token of the account.
    let authorized = http_request(
        server.local_addr,
        "GET",
        "/efbx/charts",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(authorized.status, 401);
    assert_eq!(
        authorized.body,
        br#"{"status":"unauthorized","error":"Signed-in user unavailable"}"#
    );

    let public_simbrief = http_get(server.local_addr, "/efbx/simbrief/json");
    assert_eq!(public_simbrief.status, 404);

    let loopback_development = http_get(server.local_addr, "/efbx/charts?dev=1");
    assert_eq!(loopback_development.status, 401);

    let duplicate_development = http_get(server.local_addr, "/efbx/charts?dev=1&dev=1");
    assert_eq!(duplicate_development.status, 403);
    assert_eq!(
        duplicate_development.header("x-efbx-access-error"),
        Some("missing_token")
    );

    let oauth_callback = http_get(server.local_addr, "/oauth/callback");
    assert_eq!(oauth_callback.status, 400);
    assert_eq!(
        oauth_callback.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert!(String::from_utf8_lossy(&oauth_callback.body).contains("class=\"statusPill failed\""));

    let oauth_close = http_get(server.local_addr, "/oauth/close");
    assert_eq!(oauth_close.status, 200);
    assert_eq!(oauth_close.header("content-type"), Some("application/json"));
    assert_eq!(oauth_close.body, br#"{"success":true}"#);

    let oauth_login_without_token = http_get(server.local_addr, "/oauth/login");
    assert_eq!(oauth_login_without_token.status, 403);

    let oauth_login = http_request(
        server.local_addr,
        "GET",
        "/oauth/login",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(oauth_login.status, 200);
    assert_eq!(
        oauth_login.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    let login_body: serde_json::Value =
        serde_json::from_slice(&oauth_login.body).expect("valid OAuth login JSON");
    assert_eq!(login_body["success"], serde_json::Value::Bool(true));
    let auth_url = login_body["authUrl"]
        .as_str()
        .expect("OAuth authorization URL");
    assert!(auth_url.starts_with("https://auth.vatsim.net/oauth/authorize?"));
    assert!(auth_url.contains("response_type=code"));
    assert!(auth_url.contains("client_id=1796"));
    assert!(auth_url.contains("code_challenge_method=S256"));

    // The original refuses the paths of the tiles that do not name an
    // archive of the navigation data.
    let resource = http_request(
        server.local_addr,
        "GET",
        "/efbx/tiles/example.png",
        &[
            ("Cookie", &format!("EFBX-Resources={resources}")),
            ("Referer", &format!("http://{}/", server.local_addr)),
        ],
    );
    assert_eq!(resource.status, 400);
    assert_eq!(resource.body, br#"{"error":"Invalid tile archive path"}"#);

    let invalid_cookie = http_request(
        server.local_addr,
        "GET",
        "/efbx/tiles/example.png",
        &[
            ("Cookie", "EFBX-Resources=resources.invalid"),
            ("Referer", &format!("http://{}/", server.local_addr)),
        ],
    );
    assert_eq!(invalid_cookie.status, 403);
    assert_eq!(
        invalid_cookie.header("x-efbx-access-error"),
        Some("app_header_required_or_resource_cookie_expired")
    );

    let status = http_get(server.local_addr, "/openefb/status");
    assert!(String::from_utf8_lossy(&status.body).contains("\"accountBound\":true"));

    server.shutdown();
}

#[test]
fn encrypted_application_archives_override_disk_files_after_authentication() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    let before_authentication = http_get(server.local_addr, "/js/common.js");
    assert_eq!(before_authentication.status, 200);
    assert_eq!(before_authentication.body, b"disk-common-js");

    server.bind_account("12345").expect("bind the test account");
    server
        .set_archive_key_base64(&test_archive_key_base64())
        .expect("configure the archive key");

    let archived = http_get(server.local_addr, "/js/common.js");
    assert_eq!(archived.status, 200);
    assert_eq!(archived.body, b"archive-common-js");
    assert_eq!(
        archived.header("content-type"),
        Some("application/javascript")
    );
    assert_eq!(
        archived.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(
        archived.header("x-efbx-cache-mode"),
        Some("dynamic-asset-no-cache")
    );

    let case_insensitive = http_get(server.local_addr, "/js/assets/widget.js");
    assert_eq!(case_insensitive.status, 200);
    assert_eq!(case_insensitive.body, b"archive-widget-js");

    let archived_html = http_get(server.local_addr, "/js/index.html");
    assert_eq!(archived_html.status, 200);
    let archived_html_body = String::from_utf8_lossy(&archived_html.body);
    assert!(archived_html_body.contains("<script data-efbx-api-bootstrap>"));
    assert!(archived_html_body.contains("const token = \"js."));
    assert_eq!(
        archived_html.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        archived_html.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(
        archived_html.header("x-efbx-cache-mode"),
        Some("index-revalidate")
    );
    assert!(archived_html
        .header("set-cookie")
        .is_some_and(|cookie| cookie.starts_with("EFBX-Resources=resources.")));

    let app_token = bootstrap_token(&archived_html);
    let app_resources = response_cookie(&archived_html, "EFBX-Resources");
    let app_resource = http_request(
        server.local_addr,
        "GET",
        "/efbx/tiles/example.png",
        &[
            ("Cookie", &format!("EFBX-Resources={app_resources}")),
            (
                "Referer",
                &format!("http://{}/js/index.html", server.local_addr),
            ),
        ],
    );
    assert_eq!(app_resource.status, 403);
    assert_eq!(
        app_resource.header("x-efbx-access-error"),
        Some("page_not_allowed")
    );
    assert!(app_token.starts_with("js."));

    let partial = http_request(
        server.local_addr,
        "GET",
        "/js/common.js",
        &[("Range", "bytes=9-13")],
    );
    assert_eq!(partial.status, 206);
    assert_eq!(partial.body, b"ommon");
    assert_eq!(partial.header("content-range"), Some("bytes 9-13/17"));

    let status = http_get(server.local_addr, "/openefb/status");
    assert!(String::from_utf8_lossy(&status.body).contains("\"archiveKeyConfigured\":true"));

    server.shutdown();
}

#[test]
fn rejects_invalid_archive_session_keys_without_restarting() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    assert!(server.set_archive_key_base64("not base64").is_err());
    assert!(server
        .set_archive_key_base64(&BASE64.encode([0_u8; 17]))
        .is_err());

    server
        .set_archive_key_base64(&test_archive_key_base64())
        .expect("configure a valid archive key");
    let response = http_get(server.local_addr, "/js/common.js");
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"archive-common-js");

    server.shutdown();
}

#[test]
fn supports_single_byte_ranges_and_rejects_invalid_ranges() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    let partial = http_request(
        server.local_addr,
        "GET",
        "/asset.txt",
        &[("Range", "bytes=2-5")],
    );
    assert_eq!(partial.status, 206);
    assert_eq!(partial.body, b"2345");
    assert_eq!(partial.header("content-range"), Some("bytes 2-5/10"));
    assert_eq!(partial.header("accept-ranges"), Some("bytes"));
    assert_eq!(partial.header("content-length"), Some("4"));

    let suffix = http_request(
        server.local_addr,
        "GET",
        "/asset.txt",
        &[("Range", "bytes=-3")],
    );
    assert_eq!(suffix.status, 206);
    assert_eq!(suffix.body, b"789");
    assert_eq!(suffix.header("content-range"), Some("bytes 7-9/10"));

    let invalid = http_request(
        server.local_addr,
        "GET",
        "/asset.txt",
        &[("Range", "bytes=0-1,3-4")],
    );
    assert_eq!(invalid.status, 416);
    assert_eq!(invalid.header("content-range"), Some("bytes */10"));
    assert!(invalid.body.is_empty());

    let missing = http_get(server.local_addr, "/missing.txt");
    assert_eq!(missing.status, 404);

    server.shutdown();
}

#[test]
fn rejects_paths_that_escape_the_frontend_root() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    for path in [
        "/../secret.txt",
        "/%2e%2e/secret.txt",
        "/%2e%2e%2fsecret.txt",
        "/..%5csecret.txt",
    ] {
        let response = http_get(server.local_addr, path);
        assert_eq!(response.status, 400, "unexpected response for {path}");
        assert!(
            !response.body.windows(6).any(|window| window == b"secret"),
            "the response exposed a file outside the frontend root for {path}"
        );
    }

    server.shutdown();
}

#[test]
fn supports_head_requests_without_a_response_body() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    let response = http_request(server.local_addr, "HEAD", "/asset.txt", &[]);
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-length"), Some("10"));
    assert!(response.body.is_empty());

    server.shutdown();
}

/// The account session that the persistence routes require.
fn test_session() -> AuthenticatedSession {
    AuthenticatedSession {
        access_token: "stored-access-token".to_owned(),
        refresh_token: None,
        user_id: "12345".to_owned(),
        aes_key_base64: None,
        username: "tester".to_owned(),
        email: "tester@example.invalid".to_owned(),
        first_name: "Test".to_owned(),
        last_name: "User".to_owned(),
        image: String::new(),
        premium: false,
        founder: false,
        developer: false,
        device_identity: "a".repeat(64),
    }
}

/// A temporary `%APPDATA%\efbX` directory for the persistence routes.
fn test_app_data() -> PathBuf {
    let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
    let directory = std::env::temp_dir().join(format!(
        "openefb-app-data-test-{}-{sequence}",
        std::process::id()
    ));
    fs::create_dir_all(&directory).expect("create the test app data directory");
    directory
}

#[test]
fn stores_the_settings_document_and_keeps_the_refresh_credentials() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"refreshToken":"keep-me","loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let stored = http_post(
        server.local_addr,
        "/efbx/settings/store",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/json"),
        ],
        br#"{"root":{"loggedInUserID":"12345"},"saved":true}"#,
    );
    assert_eq!(stored.status, 200);
    assert_eq!(stored.header("content-type"), Some("text/plain"));
    assert_eq!(
        stored.body,
        b"Settings data received and stored successfully."
    );

    let saved: serde_json::Value =
        serde_json::from_slice(&fs::read(app_data.join("Settings.json")).expect("read"))
            .expect("valid stored settings");
    assert_eq!(
        saved["root"]["refreshToken"],
        serde_json::Value::String("keep-me".into())
    );
    assert_eq!(saved["saved"], serde_json::Value::Bool(true));

    let invalid = http_post(
        server.local_addr,
        "/efbx/settings/store",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/json"),
        ],
        b"not json",
    );
    assert_eq!(invalid.status, 400);
    assert_eq!(
        invalid.body,
        br#"{"error":"Settings JSON was invalid and was not saved."}"#
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn repairs_a_corrupt_settings_file_from_its_backup_at_startup() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(app_data.join("Settings.json"), b"not json")
        .expect("write the corrupt settings file");
    fs::write(
        app_data.join("Settings.backup.json"),
        br#"{"root":{"loggedInUserID":"12345","accessCode":"restored"}}"#,
    )
    .expect("write the settings backup");

    server.set_app_data_root(Some(app_data.clone()));
    server.bind_account("12345").expect("bind the test account");

    let repaired: serde_json::Value =
        serde_json::from_slice(&fs::read(app_data.join("Settings.json")).expect("read"))
            .expect("valid repaired settings");
    assert_eq!(
        repaired["root"]["accessCode"],
        serde_json::Value::String("restored".into())
    );

    let preserved: Vec<_> = fs::read_dir(&app_data)
        .expect("list the app data directory")
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("Settings.corrupt.")
        })
        .collect();
    assert_eq!(preserved.len(), 1, "the corrupt file was not preserved");

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn keeps_a_last_known_good_backup_and_an_hourly_history() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"refreshToken":"keep-me","loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let stored = http_post(
        server.local_addr,
        "/efbx/settings/store",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/json"),
        ],
        br#"{"root":{"loggedInUserID":"12345"},"saved":true}"#,
    );
    assert_eq!(stored.status, 200);

    let backup: serde_json::Value =
        serde_json::from_slice(&fs::read(app_data.join("Settings.backup.json")).expect("read"))
            .expect("valid settings backup");
    assert_eq!(
        backup["root"]["refreshToken"],
        serde_json::Value::String("keep-me".into())
    );
    assert!(
        backup["saved"].is_null(),
        "the backup was taken after the save"
    );

    let history = fs::read_dir(app_data.join("SettingsBackups"))
        .expect("read the history directory")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(history.len(), 1, "unexpected history files: {history:?}");
    assert!(
        history[0].starts_with("Settings_") && history[0].ends_with(".json"),
        "unexpected history file: {history:?}"
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn stores_and_reads_the_simulator_data_cache() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let empty = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/getdata",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(empty.status, 200);
    assert_eq!(empty.header("content-type"), Some("application/json"));
    assert_eq!(empty.body, b"{}");

    let stored = http_post(
        server.local_addr,
        "/efbx/simdata/storedata",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/json"),
        ],
        br#"{"latitude":51.4}"#,
    );
    assert_eq!(stored.status, 200);
    assert_eq!(stored.header("content-type"), Some("text/plain"));
    assert_eq!(
        stored.body,
        b"LastState data received and stored successfully."
    );

    let cached = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/getdata",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(cached.status, 200);
    assert_eq!(cached.body, br#"{"latitude":51.4}"#);

    server.shutdown();
}

/// The uppercase hexadecimal SHA-256 digest of a value.
fn sha256_hex_uppercase(value: &[u8]) -> String {
    let digest = Sha256::digest(value);
    digest
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            use std::fmt::Write;
            let _ = write!(text, "{byte:02X}");
            text
        })
}

#[test]
fn matches_the_api_routes_without_regard_to_case() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let mixed_case = http_request(
        server.local_addr,
        "GET",
        "/EFBX/Settings/Get",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(mixed_case.status, 200);
    assert_eq!(mixed_case.header("content-type"), Some("application/json"));

    server.shutdown();
}

#[test]
fn applies_the_original_cross_origin_headers() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let asset = http_get(server.local_addr, "/site.css");
    assert_eq!(asset.header("access-control-allow-origin"), Some("*"));
    assert_eq!(
        asset.header("access-control-allow-methods"),
        Some("GET, POST, PUT, DELETE, OPTIONS")
    );
    assert_eq!(
        asset.header("access-control-allow-headers"),
        Some(
            "Content-Type, Accept, X-Requested-With, X-EFBX-Discord-UI, Range, If-Range, If-None-Match, If-Modified-Since"
        )
    );

    let api = http_request(
        server.local_addr,
        "GET",
        "/efbx/settings/get",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(api.status, 200);
    assert_eq!(api.header("access-control-allow-origin"), None);
    assert!(api.header("access-control-allow-methods").is_some());

    let denied = http_request(server.local_addr, "GET", "/efbx/charts", &[]);
    assert_eq!(denied.status, 403);
    assert_eq!(denied.header("access-control-allow-origin"), None);

    let identity = http_get(server.local_addr, "/efbx/admin/macent");
    assert_eq!(identity.status, 200);
    assert_eq!(
        identity.header("access-control-allow-origin"),
        Some("https://account.efbx.io")
    );
    assert_eq!(
        identity.header("access-control-allow-private-network"),
        Some("true")
    );
    assert_eq!(identity.header("cache-control"), Some("no-store"));

    server.shutdown();
}

#[test]
fn answers_the_preflight_requests_with_an_empty_body() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let preflight = http_request(server.local_addr, "OPTIONS", "/efbx/settings/get", &[]);
    assert_eq!(preflight.status, 200);
    assert!(preflight.body.is_empty());

    let static_preflight = http_request(server.local_addr, "OPTIONS", "/site.css", &[]);
    assert_eq!(static_preflight.status, 200);
    assert!(static_preflight.body.is_empty());

    let private_store = http_request(server.local_addr, "OPTIONS", "/efbx/private-store", &[]);
    assert_eq!(private_store.status, 405);
    assert_eq!(
        private_store.body,
        br#"{"ok":false,"error":"method_not_allowed"}"#
    );

    server.shutdown();
}

#[test]
fn serves_the_encrypted_navigation_pack_like_the_original() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The test server starts without an installed navigation pack.
    let empty = frontend.base.join("navdata-empty");
    fs::create_dir_all(&empty).expect("create the empty navigation folder");
    server.set_navigation_pack_folder(Some(empty));

    // Without an installed navigation pack the original answers `404`.
    let missing = http_request(
        server.local_addr,
        "GET",
        "/efbx/navdata/navaids.pmtiles",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(missing.status, 404);
    assert!(missing.body.is_empty());

    let plaintext: Vec<u8> = (0..100_000_u32).map(|value| (value % 251) as u8).collect();
    let folder = frontend.base.join("navdata");
    fs::create_dir_all(&folder).expect("create the navigation folder");
    fs::write(folder.join("nav2612.dat"), test_nav_pack(&plaintext))
        .expect("write the navigation pack");
    server.set_navigation_pack_folder(Some(folder));

    let partial = http_request(
        server.local_addr,
        "GET",
        "/efbx/navdata/navaids.pmtiles",
        &[("X-EFBX-Access", &token), ("Range", "bytes=10-19")],
    );
    assert_eq!(partial.status, 206);
    assert_eq!(partial.header("accept-ranges"), Some("bytes"));
    assert_eq!(
        partial.header("cache-control"),
        Some("private, max-age=3600")
    );
    assert_eq!(
        partial.header("access-control-expose-headers"),
        Some("Accept-Ranges, Content-Range, Content-Length")
    );
    assert_eq!(
        partial.header("content-type"),
        Some("application/octet-stream")
    );
    assert_eq!(partial.header("content-length"), Some("10"));
    assert_eq!(partial.header("content-range"), Some("bytes 10-19/100000"));
    assert_eq!(partial.body, &plaintext[10..20]);

    // A range that crosses a chunk boundary is decrypted as well.
    let crossing = http_request(
        server.local_addr,
        "GET",
        "/efbx/navdata/navaids.pmtiles",
        &[("X-EFBX-Access", &token), ("Range", "bytes=65530-65540")],
    );
    assert_eq!(crossing.status, 206);
    assert_eq!(crossing.body, &plaintext[65_530..65_541]);

    // The original only accepts `bytes=<start>-<end>` and `bytes=<start>-`.
    let invalid = http_request(
        server.local_addr,
        "GET",
        "/efbx/navdata/navaids.pmtiles",
        &[("X-EFBX-Access", &token), ("Range", "bytes=-10")],
    );
    assert_eq!(invalid.status, 416);
    assert_eq!(invalid.header("content-range"), Some("bytes */100000"));
    assert!(invalid.body.is_empty());

    // An unknown archive of the pack is missing.
    let unknown = http_request(
        server.local_addr,
        "GET",
        "/efbx/navdata/airways.pmtiles",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(unknown.status, 404);

    let head = http_request(
        server.local_addr,
        "HEAD",
        "/efbx/navdata/navaids.pmtiles",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(head.status, 200);
    assert_eq!(head.header("content-length"), Some("100000"));
    assert!(head.body.is_empty());

    server.shutdown();
}

#[test]
fn separates_the_private_store_json_failures() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server
        .apply_session(&test_session(), &[AppCatalogueEntry::new("42", "eBrief")])
        .expect("apply the test session");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);
    let origin = format!("http://{}", server.local_addr);
    let headers = [
        ("X-EFBX-Access", token.as_str()),
        ("X-EfbX-Private-Store", "1"),
        ("Origin", origin.as_str()),
        ("Content-Type", "application/json"),
    ];

    let malformed = http_post(
        server.local_addr,
        "/efbx/private-store",
        &headers,
        b"not json",
    );
    assert_eq!(malformed.status, 400);
    assert_eq!(
        malformed.body,
        br#"{"ok":false,"error":"invalid_json_or_store_data_preserved"}"#
    );

    let not_an_object = http_post(server.local_addr, "/efbx/private-store", &headers, b"[1,2]");
    assert_eq!(not_an_object.status, 400);
    assert_eq!(
        not_an_object.body,
        br#"{"ok":false,"error":"invalid_json_or_store_data_preserved"}"#
    );

    let trailing = http_post(
        server.local_addr,
        "/efbx/private-store",
        &headers,
        br#"{"appFolder":"eBrief"} trailing"#,
    );
    assert_eq!(trailing.status, 400);
    assert_eq!(trailing.body, br#"{"ok":false,"error":"invalid_json"}"#);

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

/// The document of the aircraft profiles that the tests use.
const TEST_AIRCRAFT_PROFILES: &str = r#"{
  "schemaVersion": 2,
  "aircraft": [
    {
      "name": "Generic Test Aircraft",
      "fuel": { "route": "generic_msfs_tanks", "gsxRefuelRateKgPerMinute": 1200 },
      "payload": { "route": "generic_msfs_stations" },
      "doors": {
        "route": "msfs2024_native",
        "doorControls": [
          {
            "pointIndex": 0,
            "id": "point_0",
            "showOnDoorsPage": true,
            "doorNames": [ "LEFT FWD ENTRY" ]
          },
          {
            "pointIndex": 1,
            "id": "point_1",
            "showOnDoorsPage": true,
            "doorNames": [ "RIGHT FWD ENTRY" ]
          }
        ]
      },
      "groundEquipment": {
        "route": "lvars",
        "stateMonitors": {
          "gpu": {
            "lvar": "L:TEST_GPU",
            "connectedValue": 1,
            "disconnectedValue": 0
          }
        }
      },
      "aircraftFolderContains": [ "test" ]
    },
    {
      "name": "TFDi MD-11",
      "fuel": { "route": "tfdi_md11", "gsxRefuelRateKgPerMinute": 1200 },
      "payload": { "route": "tfdi_md11_zfw" },
      "aircraftFolderContains": [ "tfdi-md11" ]
    },
    {
      "name": "iniBuilds A350",
      "fuel": { "route": "inibuilds_setfuel" },
      "payload": { "route": "inibuilds_a350_setzfw" },
      "aircraftFolderContains": [ "inibuilds-a350" ]
    },
    {
      "name": "BlueBird 757",
      "fuel": { "route": "bbs_757_setfuel", "gsxRefuelRateKgPerMinute": 1200 },
      "payload": { "route": "bbs_757_lvars" },
      "aircraftFolderContains": [ "bbs-757" ]
    },
    {
      "name": "PMDG 737",
      "fuel": { "route": "pmdg_737", "gsxRefuelRateKgPerMinute": 1200 },
      "payload": { "route": "pmdg_737_cdu_zfw" },
      "aircraftFolderContains": [ "pmdg-737" ]
    }
  ]
}"#;

/// A fake aircraft that records the writes of the routes.
struct FakeAircraft {
    title: String,
    tanks: Vec<openefb_server::aircraft_ops::FuelTankStatus>,
    stations: Vec<openefb_server::PayloadStation>,
    written_fuel: std::sync::Mutex<Vec<(String, f64)>>,
    written_payload: std::sync::Mutex<Vec<(i64, f64)>>,
    written_variables: std::sync::Mutex<Vec<(String, f64)>>,
    written_doors: std::sync::Mutex<Vec<(String, String, bool)>>,
    written_equipment: std::sync::Mutex<Vec<String>>,
    written_gpu: std::sync::Mutex<Vec<String>>,
    written_events: std::sync::Mutex<Vec<(u32, String, u32, u32)>>,
    written_comm_bus: std::sync::Mutex<
        Vec<(
            String,
            openefb_simconnect::transport::CommBusBroadcast,
            Vec<u8>,
        )>,
    >,
    zfw_kg: std::sync::Mutex<Option<f64>>,
    pmdg_cdu: std::sync::Mutex<FakeCduState>,
    pmdg_keys: std::sync::Mutex<Vec<(String, u32)>>,
    pmdg_weight_unit: std::sync::Mutex<Option<bool>>,
    native_parkings: std::sync::Mutex<Vec<openefb_server::NativeParking>>,
    native_jetways: std::sync::Mutex<Vec<openefb_server::NativeJetway>>,
    jetway_toggles: std::sync::Mutex<usize>,
}

impl FakeAircraft {
    fn new() -> Self {
        Self {
            title: "Test Aircraft".to_owned(),
            tanks: vec![
                openefb_server::aircraft_ops::FuelTankStatus {
                    name: "LEFT",
                    capacity_kg: 5000.0,
                    level_kg: 1000.0,
                },
                openefb_server::aircraft_ops::FuelTankStatus {
                    name: "RIGHT",
                    capacity_kg: 5000.0,
                    level_kg: 1000.0,
                },
            ],
            stations: vec![
                openefb_server::PayloadStation {
                    index: 1,
                    name: "Cabin 1".to_owned(),
                    weight_pounds: 0.0,
                },
                openefb_server::PayloadStation {
                    index: 2,
                    name: "Cargo 1".to_owned(),
                    weight_pounds: 0.0,
                },
            ],
            written_fuel: std::sync::Mutex::new(Vec::new()),
            written_payload: std::sync::Mutex::new(Vec::new()),
            written_variables: std::sync::Mutex::new(Vec::new()),
            written_doors: std::sync::Mutex::new(Vec::new()),
            written_equipment: std::sync::Mutex::new(Vec::new()),
            written_gpu: std::sync::Mutex::new(Vec::new()),
            written_events: std::sync::Mutex::new(Vec::new()),
            written_comm_bus: std::sync::Mutex::new(Vec::new()),
            zfw_kg: std::sync::Mutex::new(None),
            pmdg_cdu: std::sync::Mutex::new(FakeCduState::new()),
            pmdg_keys: std::sync::Mutex::new(Vec::new()),
            pmdg_weight_unit: std::sync::Mutex::new(Some(true)),
            native_parkings: std::sync::Mutex::new(Vec::new()),
            native_jetways: std::sync::Mutex::new(Vec::new()),
            jetway_toggles: std::sync::Mutex::new(0),
        }
    }

    /// The events that the routes sent into the CommBus of the simulator.
    fn comm_bus_events(
        &self,
    ) -> Vec<(
        String,
        openefb_simconnect::transport::CommBusBroadcast,
        Vec<u8>,
    )> {
        self.written_comm_bus
            .lock()
            .map(|events| events.clone())
            .unwrap_or_default()
    }

    /// Gives the fake aircraft the tanks of an aircraft.
    fn with_tanks(mut self, tanks: Vec<openefb_server::aircraft_ops::FuelTankStatus>) -> Self {
        if !tanks.is_empty() {
            self.tanks = tanks;
        }
        self
    }
}

/// A key of the CDU of the fake aircraft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FakeCduAction {
    /// The key that opens the menu.
    Menu,
    /// The first key of the left column.
    L1,
    /// The second key of the left column.
    L2,
    /// The fifth key of the right column.
    R5,
    /// The sixth key of the right column.
    R6,
    /// The second key of the right column.
    R2,
    /// The third key of the right column.
    R3,
    /// A digit of the keyboard.
    Digit(u8),
    /// The key of the point.
    Dot,
    /// The key that clears the scratchpad.
    Clear,
}

/// The state of the CDU of the fake aircraft.
///
/// The original reads the screen of the CDU of the PMDG aircraft and drives
/// it with the keys of the aircraft. The fake aircraft walks the same pages
/// as the real one: the menu holds the label of the FS Actions page, the
/// FS Actions page holds the label of the page of the fuel and of the page
/// of the payload, the page of the fuel holds the label of the total of the
/// fuel and the page of the payload holds the label of the zero fuel weight
/// and of the level of the load.
#[derive(Debug, Clone)]
struct FakeCduState {
    /// The title of the page.
    title: String,
    /// The rows of the keys of the CDU.
    rows: Vec<(String, String)>,
    /// The scratchpad of the CDU.
    scratchpad: String,
    /// The zero fuel weight that the operator entered, in thousands of the
    /// unit of the aircraft.
    zfw_thousands: Option<f64>,
    /// The level of the load that the operator entered.
    load_level: String,
}

impl FakeCduState {
    /// Builds the state of a CDU that shows its menu.
    fn new() -> Self {
        Self {
            title: "MENU".to_owned(),
            rows: (0..6).map(|_| (String::new(), String::new())).collect(),
            scratchpad: String::new(),
            zfw_thousands: None,
            load_level: String::new(),
        }
    }

    /// Reads the screen of the CDU.
    fn screen(&self) -> openefb_server::PmdgCduScreen {
        let mut lines = vec![String::new(); 14];
        lines[0] = self.title.clone();
        for (index, (left, right)) in self.rows.iter().enumerate() {
            let (left_upper, left_lower) = split_label(left);
            let (right_upper, right_lower) = split_label(right);
            lines[index * 2 + 1] = format!("{left_upper}{right_upper}");
            lines[index * 2 + 2] = format!("{left_lower}{right_lower}");
        }
        if self.title == "PAYLOAD" {
            // The aircraft shows the value that the operator entered next to
            // the label of the key.
            patch_value(&mut lines[4], 12, &self.zfw_thousands_text());
            patch_value(&mut lines[6], 12, &self.load_level);
        }
        lines[13] = self.scratchpad.clone();
        openefb_server::PmdgCduScreen {
            powered: true,
            lines,
        }
    }

    /// The zero fuel weight that the CDU shows.
    fn zfw_thousands_text(&self) -> String {
        self.zfw_thousands
            .map(|thousands| format!("{thousands:.1}"))
            .unwrap_or_default()
    }

    /// The zero fuel weight that the aircraft accepted, in kilograms.
    ///
    /// The original reads the zero fuel weight of the PMDG aircraft out of
    /// the local variable `L:ZFW_Lvar`, which holds the amount in pounds.
    fn zfw_kg(&self) -> Option<f64> {
        self.zfw_thousands.map(|thousands| thousands * 1000.0)
    }

    /// Presses one key of the CDU.
    fn press(&mut self, action: FakeCduAction) {
        match action {
            FakeCduAction::Menu => {
                self.title = "MENU".to_owned();
                self.rows = (0..6).map(|_| (String::new(), String::new())).collect();
                self.rows[4].1 = "FS ACTIONS".to_owned();
                self.scratchpad.clear();
            }
            FakeCduAction::R5 => {
                self.title = "FS ACTIONS".to_owned();
                self.rows = (0..6).map(|_| (String::new(), String::new())).collect();
                self.rows[0].0 = "FUEL".to_owned();
                self.rows[1].0 = "PAYLOAD".to_owned();
                self.scratchpad.clear();
            }
            FakeCduAction::R6 => {
                self.title = "FUEL".to_owned();
                self.rows = (0..6).map(|_| (String::new(), String::new())).collect();
                self.rows[0].0 = "TOTAL".to_owned();
                self.scratchpad.clear();
            }
            FakeCduAction::L1 => {
                if self.title == "FS ACTIONS" {
                    self.title = "FUEL".to_owned();
                    self.rows = (0..6).map(|_| (String::new(), String::new())).collect();
                    self.rows[0].0 = "TOTAL".to_owned();
                } else {
                    // The original hands the scratchpad to the page of the
                    // fuel and clears it.
                    self.scratchpad.clear();
                }
            }
            FakeCduAction::L2 => {
                if self.title == "FS ACTIONS" {
                    self.title = "PAYLOAD".to_owned();
                    self.rows = (0..6).map(|_| (String::new(), String::new())).collect();
                    self.rows[1].1 = "ZFW".to_owned();
                    self.rows[2].1 = "LOAD".to_owned();
                } else {
                    self.scratchpad.clear();
                }
            }
            FakeCduAction::R2 => {
                if self.title == "PAYLOAD" {
                    self.zfw_thousands = self.scratchpad.parse::<f64>().ok();
                }
                self.scratchpad.clear();
            }
            FakeCduAction::R3 => {
                if self.title == "PAYLOAD" {
                    self.load_level = self.scratchpad.clone();
                }
                self.scratchpad.clear();
            }
            FakeCduAction::Digit(digit) => {
                self.scratchpad.push(char::from(b'0' + digit));
            }
            FakeCduAction::Dot => self.scratchpad.push('.'),
            FakeCduAction::Clear => self.scratchpad.clear(),
        }
    }
}

/// Writes a value into a part of a line of the CDU.
fn patch_value(line: &mut String, start: usize, value: &str) {
    let mut characters: Vec<char> = line.chars().collect();
    for (offset, character) in value.chars().take(12).enumerate() {
        if start + offset < characters.len() {
            characters[start + offset] = character;
        }
    }
    *line = characters.into_iter().collect();
}

/// Splits a label of the CDU into its upper and its lower half.
///
/// The original reads the label of the left column of a key out of the first
/// twelve glyphs of the line and the label of the right column out of the
/// last twelve glyphs of the line.
fn split_label(label: &str) -> (String, String) {
    let characters: Vec<char> = label.chars().collect();
    let upper: String = characters.iter().take(12).collect();
    let lower: String = characters.iter().skip(12).take(12).collect();
    (pad_glyphs(&upper), pad_glyphs(&lower))
}

/// Fills a part of a line of the CDU with spaces.
fn pad_glyphs(text: &str) -> String {
    let mut padded: String = text.chars().take(12).collect();
    while padded.chars().count() < 12 {
        padded.push(' ');
    }
    padded
}

/// The action of a key of the CDU of the PMDG aircraft.
///
/// The original sends the keys of the CDU as the events of the simulator.
fn fake_cdu_action(event: u32) -> Option<FakeCduAction> {
    Some(match event {
        // The menu of the right CDU of the PMDG 737, its second physical
        // position and the menu of the centre CDU of the PMDG 777.
        70_255 | 70_261 | 70_307 => FakeCduAction::Menu,
        70_238 | 70_285 => FakeCduAction::L1,
        70_239 => FakeCduAction::L2,
        70_245 => FakeCduAction::R2,
        70_246 => FakeCduAction::R3,
        70_248 => FakeCduAction::R5,
        70_296 => FakeCduAction::R6,
        // The digits of the right CDU of the PMDG 737.
        70_265..=70_273 => FakeCduAction::Digit((event - 70_265 + 1) as u8),
        70_275 => FakeCduAction::Digit(0),
        // The digits of the centre CDU of the PMDG 777.
        70_311..=70_319 => FakeCduAction::Digit((event - 70_311 + 1) as u8),
        70_321 => FakeCduAction::Digit(0),
        70_274 => FakeCduAction::Dot,
        70_306 | 70_352 => FakeCduAction::Clear,
        _ => return None,
    })
}

impl openefb_server::AircraftOps for FakeAircraft {
    fn aircraft_title(&self) -> String {
        self.title.clone()
    }

    fn connected(&self) -> bool {
        true
    }

    fn fuel_tanks(&self) -> Vec<openefb_server::aircraft_ops::FuelTankStatus> {
        self.tanks.clone()
    }

    fn payload_stations(&self) -> Vec<openefb_server::aircraft_ops::PayloadStationInfo> {
        self.stations
            .iter()
            .map(|station| openefb_server::aircraft_ops::PayloadStationInfo {
                index: station.index,
                name: station.name.clone(),
                weight_kg: station.weight_pounds * 0.453_592_37,
            })
            .collect()
    }

    fn empty_weight_kg(&self) -> f64 {
        40_000.0
    }

    fn payload_kg(&self) -> f64 {
        // The original reads the weight balance of the aircraft, so the fake
        // aircraft reports the zero fuel weight that the test gave it.
        self.zfw_kg
            .lock()
            .map(|zfw| zfw.unwrap_or(0.0) - 40_000.0)
            .unwrap_or(0.0)
    }

    fn set_fuel_tank_level_kg<'a>(
        &'a self,
        tank: &'a str,
        level_kg: f64,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut written) = self.written_fuel.lock() {
                written.push((tank.to_owned(), level_kg));
            }
            Ok(())
        })
    }

    fn set_payload_station_weight_kg<'a>(
        &'a self,
        index: i64,
        weight_kg: f64,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut written) = self.written_payload.lock() {
                written.push((index, weight_kg));
            }
            Ok(())
        })
    }

    fn set_local_variable<'a>(
        &'a self,
        name: &'a str,
        value: f64,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut written) = self.written_variables.lock() {
                written.push((name.to_owned(), value));
            }
            Ok(())
        })
    }

    fn read_local_variable<'a>(
        &'a self,
        name: &'a str,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<f64, String>> {
        Box::pin(async move {
            // The PMDG aircraft publishes the zero fuel weight that it
            // accepted in its own local variable, in pounds.
            if name == "L:ZFW_Lvar" {
                let zfw_kg = self
                    .pmdg_cdu
                    .lock()
                    .ok()
                    .and_then(|cdu| cdu.zfw_kg())
                    .unwrap_or(0.0);
                return Ok(zfw_kg * 2.204_622_621_85);
            }
            // The fake answers with the value that the route wrote into the
            // variable before, the way the simulator answers the register of
            // the electronic flight bag of the aircraft.
            let variables = self
                .written_variables
                .lock()
                .map(|variables| variables.clone())
                .unwrap_or_default();
            Ok(variables
                .iter()
                .rev()
                .find(|(written, _)| written == name)
                .map(|(_, value)| *value)
                .unwrap_or(0.0))
        })
    }

    fn send_sim_event<'a>(
        &'a self,
        event_id: u32,
        name: &'a str,
        data: u32,
        group_id: u32,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut written) = self.written_events.lock() {
                written.push((event_id, name.to_owned(), data, group_id));
            }
            Ok(())
        })
    }

    fn call_comm_bus_event<'a>(
        &'a self,
        event_name: &'a str,
        broadcast: openefb_simconnect::transport::CommBusBroadcast,
        data: &'a [u8],
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut written) = self.written_comm_bus.lock() {
                written.push((event_name.to_owned(), broadcast, data.to_vec()));
            }
            Ok(())
        })
    }

    fn set_door_state<'a>(
        &'a self,
        route: &'a str,
        control: &'a openefb_server::aircraft_ops::DoorControl,
        open: bool,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut written) = self.written_doors.lock() {
                written.push((route.to_owned(), control.id.clone(), open));
            }
            Ok(())
        })
    }

    fn release_external_equipment<'a>(
        &'a self,
        equipment: &'a str,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut written) = self.written_equipment.lock() {
                written.push(equipment.to_owned());
            }
            Ok(())
        })
    }

    fn set_pmdg_gpu<'a>(
        &'a self,
        connected: bool,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut written) = self.written_gpu.lock() {
                written.push(format!("pmdg:{connected}"));
            }
            Ok(())
        })
    }

    fn set_ifly_gpu<'a>(
        &'a self,
        connected: bool,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut written) = self.written_gpu.lock() {
                written.push(format!("ifly:{connected}"));
            }
            Ok(())
        })
    }

    fn stationary(&self) -> bool {
        true
    }

    fn read_pmdg_cdu_screen<'a>(
        &'a self,
    ) -> openefb_server::aircraft_ops::AircraftFuture<
        'a,
        Result<openefb_server::PmdgCduScreen, String>,
    > {
        Box::pin(async move {
            let cdu = self
                .pmdg_cdu
                .lock()
                .map_err(|_| "The CDU is locked.".to_owned())?;
            Ok(cdu.screen())
        })
    }

    fn press_pmdg_cdu_key<'a>(
        &'a self,
        route: &'a str,
        event_number: u32,
        _delay_ms: u64,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let Ok(mut keys) = self.pmdg_keys.lock() {
                keys.push((route.to_owned(), event_number));
            }
            let action = fake_cdu_action(event_number)
                .ok_or_else(|| format!("The CDU does not know the event {event_number}."))?;
            let mut cdu = self
                .pmdg_cdu
                .lock()
                .map_err(|_| "The CDU is locked.".to_owned())?;
            cdu.press(action);
            Ok(())
        })
    }

    fn read_pmdg_weight_unit<'a>(
        &'a self,
        _route: &'a str,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<Option<bool>, String>> {
        Box::pin(async move {
            let unit = self
                .pmdg_weight_unit
                .lock()
                .map(|unit| *unit)
                .map_err(|_| "The data of the aircraft is locked.".to_owned())?;
            Ok(unit)
        })
    }

    fn native_airport_parkings<'a>(
        &'a self,
        _icao: &'a str,
    ) -> openefb_server::aircraft_ops::AircraftFuture<
        'a,
        Result<Vec<openefb_server::NativeParking>, String>,
    > {
        Box::pin(async move {
            let parkings = self
                .native_parkings
                .lock()
                .map(|parkings| parkings.clone())
                .map_err(|_| "The data of the aircraft is locked.".to_owned())?;
            Ok(parkings)
        })
    }

    fn native_jetways<'a>(
        &'a self,
        _airport_icao: &'a str,
        _parking_indices: &'a [i32],
    ) -> openefb_server::aircraft_ops::AircraftFuture<
        'a,
        Result<Vec<openefb_server::NativeJetway>, String>,
    > {
        Box::pin(async move {
            let jetways = self
                .native_jetways
                .lock()
                .map(|jetways| jetways.clone())
                .map_err(|_| "The data of the aircraft is locked.".to_owned())?;
            Ok(jetways)
        })
    }

    fn toggle_native_jetway<'a>(
        &'a self,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let mut toggles = self
                .jetway_toggles
                .lock()
                .map_err(|_| "The data of the aircraft is locked.".to_owned())?;
            *toggles += 1;
            Ok(())
        })
    }
}

/// Starts a server that believes that a supported aircraft is loaded.
fn start_with_aircraft(frontend: &TestFrontend) -> openefb_server::ServerHandle {
    start_with_fake_aircraft(frontend).0
}

/// Starts a server that believes that a supported aircraft is loaded and
/// returns the fake aircraft with it.
fn start_with_fake_aircraft(
    frontend: &TestFrontend,
) -> (openefb_server::ServerHandle, Arc<FakeAircraft>) {
    let server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    server.set_aircraft_profiles(Some(Arc::new(
        openefb_server::AircraftProfileCatalogue::parse(TEST_AIRCRAFT_PROFILES)
            .expect("the test aircraft profiles"),
    )));
    let aircraft = Arc::new(FakeAircraft::new());
    server.set_aircraft_ops(Arc::clone(&aircraft) as Arc<dyn openefb_server::AircraftOps>);

    let mut state = SimState {
        connected: true,
        running: true,
        title: Some("Test Aircraft".to_owned()),
        aircraft_folder: Some("test-aircraft".to_owned()),
        ..SimState::default()
    };
    state.location.on_ground = true;
    state.location.engines_running = vec![false, false];
    state.updated_at = Some(SystemTime::now());
    server.publish_sim_state(state);
    (server, aircraft)
}

#[test]
fn validates_the_fuel_order_like_the_original() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original refuses a body that it cannot read.
    let invalid = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        b"not json",
    );
    assert_eq!(invalid.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&invalid.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_json"));
    assert_eq!(
        body["detail"],
        serde_json::json!("Fuel set request body must be valid JSON.")
    );

    // The original refuses an amount that is not a number.
    let missing = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"method": "instant"}"#,
    );
    assert_eq!(missing.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&missing.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("missing_or_invalid_fuel"));
    assert_eq!(
        body["detail"],
        serde_json::json!("Send totalKg with a value of 0 or greater.")
    );

    server.shutdown();
}

#[test]
fn refuses_a_payload_order_that_names_the_passengers_twice() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"passengerCount": 10, "passengerWeightKg": 800}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("ambiguous_passenger_value")
    );
    assert_eq!(
        body["detail"],
        serde_json::json!("Send passengerCount or passengerWeightKg, not both.")
    );

    server.shutdown();
}

#[test]
fn reads_a_door_command_with_a_byte_order_mark() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original reads the body with a reader that detects the byte
    // order mark of the document.
    let mut body = vec![0xEF, 0xBB, 0xBF];
    body.extend_from_slice(br#"{"open": true}"#);
    let response = http_post(
        server.local_addr,
        "/efbx/doors/set",
        &[("X-EFBX-Access", &token)],
        &body,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("A door section and boolean open value are required.")
    );

    server.shutdown();
}

#[test]
fn refuses_the_link_of_raven_when_the_request_comes_from_another_origin() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"accessCode":"stored-access-token","loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    let response = http_post(
        server.local_addr,
        "/efbx/raven/settings",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", "http://other.invalid"),
            ("Sec-Fetch-Site", "same-origin"),
        ],
        br#"{"action":"status"}"#,
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("access_denied"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_key_of_the_developer_when_the_request_comes_from_another_origin() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"accessCode":"stored-access-token","loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original accepts the route only when the request carries the origin
    // of the frontend of efbX itself.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/developer/key",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("same_origin_request_required")
    );

    // The original refuses the request of another origin before the route
    // sees it.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/developer/key",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", "http://other.invalid"),
        ],
    );
    assert_eq!(response.status, 403);
    assert_eq!(response.header("x-efbx-access-error"), Some("cross_origin"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_route_manual_without_the_entitlement() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original verifies the entitlement of the account before it installs
    // the RouteManual of Navigraph. The account of the test is not premium.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/install",
        &[("X-EFBX-Access", &token)],
        br#"{"folderName":"routemanual","repoId":"WGE2Y4D"}"#,
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("premium_apps_required"));

    server.shutdown();
}

/// Encodes the points of a route the way the original encodes them.
fn encode_route(points: &[(f64, f64)]) -> String {
    let mut encoded = String::new();
    let mut previous_latitude = 0_i64;
    let mut previous_longitude = 0_i64;
    for (lat, lon) in points {
        let latitude = (lat * 100_000.0).round() as i64;
        let longitude = (lon * 100_000.0).round() as i64;
        encode_signed_number(latitude - previous_latitude, &mut encoded);
        encode_signed_number(longitude - previous_longitude, &mut encoded);
        previous_latitude = latitude;
        previous_longitude = longitude;
    }
    encoded
}

/// Encodes one value of the route of a flight.
fn encode_signed_number(value: i64, encoded: &mut String) {
    let mut number = value << 1;
    if value < 0 {
        number = !number;
    }
    while number >= 32 {
        encoded.push((((0x20 | (number & 0x1f)) + 63) as u8) as char);
        number >>= 5;
    }
    encoded.push(((number + 63) as u8) as char);
}

/// The two flights that the repair merges.
fn repairable_logbook() -> serde_json::Value {
    serde_json::json!([
        {
            "id": "1",
            "date": "2024-05-04",
            "flightNo": "DLH400",
            "aircraftType": "A320",
            "registration": "D-AIZA",
            "departure": "EGLL",
            "arrival": "EDDM",
            "outLatLon": [51.47, -0.4543],
            "inLatLon": [51.48, -0.4553],
            "outZ": "32000",
            "inZ": "32000",
            "totalTime": 1.5,
            "night": 0.25,
            "role": "Captain",
            "engine": "CFM56",
            "captain": "Tester",
            "otherCrew": "Other",
            "remarks": "",
            "notes": "",
            "landingEvents": [],
            "routePolyline": encode_route(&[(51.47, -0.4543), (51.48, -0.4553)]),
            "routeAltFt": [0, 1000],
            "repairGapIndices": []
        },
        {
            "id": "2",
            "date": "2024-05-04",
            "flightNo": "DLH400",
            "aircraftType": "A320",
            "registration": "D-AIZA",
            "departure": "EDDM",
            "arrival": "EDDF",
            "outLatLon": [51.49, -0.4563],
            "inLatLon": [51.5, -0.4573],
            "outZ": "32000",
            "inZ": "32000",
            "totalTime": 1.25,
            "night": 0.5,
            "role": "Captain",
            "engine": "CFM56",
            "captain": "Tester",
            "otherCrew": "Other",
            "remarks": "",
            "notes": "",
            "landingEvents": [],
            "routePolyline": encode_route(&[(51.49, -0.4563), (51.5, -0.4573)]),
            "routeAltFt": [1000, 2000],
            "repairGapIndices": []
        }
    ])
}

#[test]
fn previews_and_writes_the_repair_of_the_logbook() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let flights = app_data.join("Flights");
    fs::create_dir_all(&flights).expect("create the flights directory");
    fs::write(
        flights.join("logbook.json"),
        serde_json::to_vec_pretty(&repairable_logbook()).expect("the logbook JSON"),
    )
    .expect("write the logbook file");
    server.set_app_data_root(Some(app_data.clone()));
    server.set_account_status(openefb_server::AccountStatus {
        user_group: 2,
        is_premium: true,
        is_founder: false,
    });

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);
    let repair = ("X-EFBX-Logbook-Repair", "1");

    // The preview names the flights of the repair and the joined route.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/repair",
        &[("X-EFBX-Access", &token), repair],
        br#"{"ids":["1","2"]}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid preview JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["flightIds"], serde_json::json!(["1", "2"]));
    assert_eq!(body["uncertain"], serde_json::json!(false));
    assert_eq!(body["excludedPoints"], serde_json::json!(0));
    assert_eq!(body["gapIndices"], serde_json::json!([]));
    assert_eq!(body["flightNo"], serde_json::json!("DLH400"));
    assert_eq!(body["registration"], serde_json::json!("D-AIZA"));
    assert_eq!(body["aircraftType"], serde_json::json!("A320"));
    assert_eq!(body["route"].as_array().map(Vec::len), Some(4));
    assert_eq!(body["original"].as_array().map(Vec::len), Some(2));
    assert_eq!(body["joins"].as_array().map(Vec::len), Some(1));
    assert_eq!(body["joins"][0]["confidence"], serde_json::json!("high"));
    assert_eq!(
        body["joins"][0]["droppedRecoveryPoints"],
        serde_json::json!(0)
    );
    let revision = body["revision"]
        .as_str()
        .expect("the revision of the preview")
        .to_owned();
    assert_eq!(revision.len(), 64);
    assert!(revision
        .chars()
        .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_lowercase()));

    // The preview does not change the logbook.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook",
        &[("X-EFBX-Access", &token)],
    );
    let entries: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid logbook JSON");
    assert_eq!(entries.as_array().map(Vec::len), Some(2));

    // The repair replaces the flights with the merged flight.
    let commit = format!(r#"{{"ids":["1","2"],"commit":true,"revision":"{revision}"}}"#);
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/repair",
        &[("X-EFBX-Access", &token), repair],
        commit.as_bytes(),
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["repairedId"], serde_json::json!("00000000003"));
    let backup = body["backup"]
        .as_str()
        .expect("the backup of the repair")
        .to_owned();
    assert!(backup.starts_with("logbook-before-repair-"));
    assert!(backup.ends_with(".json"));
    assert!(flights.join("Backups").join(&backup).is_file());

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook",
        &[("X-EFBX-Access", &token)],
    );
    let entries: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid logbook JSON");
    let entries = entries.as_array().expect("the entries of the logbook");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["id"], serde_json::json!("00000000003"));
    assert_eq!(entries[0]["flightNo"], serde_json::json!("DLH400"));
    assert_eq!(
        entries[0]["remarks"],
        serde_json::json!("Repair<sup>X</sup>")
    );
    assert_eq!(
        entries[0]["notes"],
        serde_json::json!("repairSourceIds:1,2")
    );
    assert_eq!(entries[0]["totalTime"], serde_json::json!(2.75));
    assert_eq!(entries[0]["night"], serde_json::json!(0.75));
    assert_eq!(
        entries[0]["routePolyline"],
        serde_json::json!(encode_route(&[
            (51.47, -0.4543),
            (51.48, -0.4553),
            (51.49, -0.4563),
            (51.5, -0.4573)
        ]))
    );
    assert_eq!(
        entries[0]["routeAltFt"],
        serde_json::json!([0, 1000, 1000, 2000])
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

/// The state of the simulator at a given moment of a flight.
struct FlightMoment {
    utc: SystemTime,
    latitude: f64,
    longitude: f64,
    altitude_ft: f64,
    ground_speed_kt: f64,
    on_ground: bool,
    vertical_speed_fps: f64,
    engines_running: Vec<bool>,
}

impl FlightMoment {
    /// The state that the server publishes.
    fn state(&self) -> SimState {
        SimState {
            connected: true,
            running: true,
            updated_at: Some(self.utc),
            title: Some("A320".to_owned()),
            location: Location {
                latitude: self.latitude,
                longitude: self.longitude,
                altitude_amsl: self.altitude_ft,
                ground_speed: self.ground_speed_kt,
                vertical_speed: self.vertical_speed_fps,
                on_ground: self.on_ground,
                engines_running: self.engines_running.clone(),
                ..Location::default()
            },
            ..SimState::default()
        }
    }
}

/// The token of the shell of a test.
fn shell_token(server: &openefb_server::ServerHandle) -> String {
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    bootstrap_token(&index)
}

/// A tiny HTTP/1.1 mock of the service that connects Navigraph.
///
/// The mock answers one request per connection with a scripted status and
/// body and records the requests that it received, so the test can assert on
/// them after the route answered.
struct MockNavigraph {
    address: SocketAddr,
}

impl MockNavigraph {
    fn start(responses: Vec<(u16, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock service");
        let address = listener.local_addr().expect("mock service address");

        std::thread::spawn(move || {
            for (status, body) in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let _ = read_request(&mut stream);
                let response = format!(
                    "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    reason_phrase(status),
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });

        Self { address }
    }
}

/// The reason of a status of the mock.
fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        410 => "Gone",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}

/// Reads a whole request of the mock, headers and body.
fn read_request(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    loop {
        let read = match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(_) => break,
        };
        request.extend_from_slice(&buffer[..read]);

        let Some(separator) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let headers = String::from_utf8_lossy(&request[..separator]).to_ascii_lowercase();
        let length = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or_default();
        if request.len() >= separator + 4 + length {
            break;
        }
    }
    String::from_utf8_lossy(&request).into_owned()
}

/// Writes the credentials of the connection of Navigraph of an account.
fn write_navigraph_credentials(users_root: &Path, folder: &str, owner: &str) -> PathBuf {
    let folder = users_root.join(folder);
    fs::create_dir_all(&folder).expect("create the folder of the account");
    let path = folder.join("Navigraph.json");
    fs::write(
        &path,
        format!(
            r#"{{"version":1,"ownerUserId":"{owner}","simbrief_access_token":"access","simbrief_refresh_token":"refresh","simbrief_token_type":"Bearer","simbrief_expires_in":"3600"}}"#
        ),
    )
    .expect("write the credentials of Navigraph");
    path
}

#[test]
fn refuses_the_session_of_navigraph_of_another_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));
    // The original refuses the credentials that another account owns.
    write_navigraph_credentials(&users_root, "12345", "67890");

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/navigraph/session",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["connected"], serde_json::json!(false));
    assert_eq!(body["access_token"], serde_json::json!(""));

    let _ = fs::remove_dir_all(&users_root);
    server.shutdown();
}

#[test]
fn refuses_to_keep_the_tokens_of_navigraph_without_an_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let service = MockNavigraph::start(vec![(
        200,
        r#"{"status":"approved","access_token":"access","refresh_token":"refresh"}"#.to_owned(),
    )]);
    server.set_navigraph_origin(Some(format!("http://{}/php/", service.address)));

    // The original keeps the tokens of the connection in the folder of the
    // account, so it refuses them when no account is signed in.
    let response = http_post(
        server.local_addr,
        "/efbx/navigraph/auth",
        &[("X-EFBX-Access", &token)],
        b"action=start",
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("auth_tokens_not_saved"));
    assert!(!users_root.join("12345").join("Navigraph.json").exists());

    let _ = fs::remove_dir_all(&users_root);
    server.shutdown();
}

/// Writes a picture of a screenshot in the folder of the account.
fn write_screenshot(folder: &Path, name: &str) -> PathBuf {
    fs::create_dir_all(folder).expect("create the folder of the screenshots");
    let path = folder.join(name);
    let picture = image::RgbImage::from_fn(64, 48, |x, y| {
        image::Rgb([(x * 4) as u8, (y * 5) as u8, 128])
    });
    picture
        .save(&path)
        .expect("write the picture of the screenshot");
    path
}

#[test]
fn refuses_the_picture_of_a_screenshot_with_an_unsafe_name() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/screenshots/render?id=..%2Fsecret&raw=1",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_picture_of_a_screenshot_with_an_unsafe_name_to_remove() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));

    let response = http_post(
        server.local_addr,
        "/efbx/screenshots/delete",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"../escape"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("Invalid screenshot id."));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_share_of_a_screenshot_without_the_entitlement() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    write_screenshot(
        &app_data.join("Screenshots"),
        "MSFS_20261214_101500_123.jpg",
    );

    let response = http_post(
        server.local_addr,
        "/efbx/screenshots/share",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"MSFS_20261214_101500_123"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("Premium Apps is required for screenshot sharing.")
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

/// The document of the aircraft profiles that the adapters of the aircraft
/// use in the tests.
const TEST_ADAPTER_AIRCRAFT_PROFILES: &str = r#"{
  "schemaVersion": 2,
  "aircraft": [
    {
      "name": "iniBuilds A320",
      "fuel": { "route": "inibuilds_setfuel", "gsxRefuelRateKgPerMinute": 1200 },
      "aircraftFolderContains": [ "inibuilds" ]
    },
    {
      "name": "BlueBird 757",
      "fuel": { "route": "bbs_757_setfuel", "gsxRefuelRateKgPerMinute": 1200 },
      "aircraftFolderContains": [ "bbs757" ]
    },
    {
      "name": "Fenix A320",
      "fuel": { "route": "fenix_graphql", "gsxRefuelRateKgPerMinute": 1200 },
      "payload": { "route": "fenix_graphql" },
      "aircraftFolderContains": [ "fenix" ]
    },
    {
      "name": "FlyByWire A32NX",
      "fuel": { "route": "flybywire_a32nx", "gsxRefuelRateKgPerMinute": 1200 },
      "aircraftFolderContains": [ "flybywire" ]
    },
    {
      "name": "FS Labs A320",
      "fuel": { "route": "fslabs_setfuel", "gsxRefuelRateKgPerMinute": 1200 },
      "aircraftFolderContains": [ "fslabs" ]
    },
    {
      "name": "PMDG 777",
      "fuel": { "route": "pmdg_777", "gsxRefuelRateKgPerMinute": 1200 },
      "aircraftFolderContains": [ "pmdg777" ]
    },
    {
      "name": "PMDG 737",
      "fuel": { "route": "pmdg_737", "gsxRefuelRateKgPerMinute": 1200 },
      "aircraftFolderContains": [ "pmdg" ]
    },
    {
      "name": "TFDi MD-11",
      "fuel": { "route": "tfdi_md11", "gsxRefuelRateKgPerMinute": 1200 },
      "aircraftFolderContains": [ "tfdi" ]
    },
    {
      "name": "iniBuilds A380",
      "fuel": { "route": "inibuilds_a380_commbus", "gsxRefuelRateKgPerMinute": 1200 },
      "aircraftFolderContains": [ "ini-a380" ]
    },
    {
      "name": "iniBuilds A220",
      "fuel": { "route": "inibuilds_a220_commbus", "gsxRefuelRateKgPerMinute": 1200 },
      "aircraftFolderContains": [ "ini-a220" ]
    }
  ]
}"#;

/// Starts a server that believes that an aircraft of the adapters of the
/// aircraft is loaded.
fn start_with_adapter_aircraft(
    frontend: &TestFrontend,
    folder: &str,
) -> (openefb_server::ServerHandle, Arc<FakeAircraft>) {
    start_with_adapter_aircraft_and_tanks(frontend, folder, Vec::new())
}

/// Starts a server that believes that an aircraft of the adapters of the
/// aircraft is loaded and that gives the aircraft its own tanks.
fn start_with_adapter_aircraft_and_tanks(
    frontend: &TestFrontend,
    folder: &str,
    tanks: Vec<openefb_server::aircraft_ops::FuelTankStatus>,
) -> (openefb_server::ServerHandle, Arc<FakeAircraft>) {
    let server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    server.set_aircraft_profiles(Some(Arc::new(
        openefb_server::AircraftProfileCatalogue::parse(TEST_ADAPTER_AIRCRAFT_PROFILES)
            .expect("the test aircraft profiles of the adapters"),
    )));
    let aircraft = Arc::new(FakeAircraft::new().with_tanks(tanks));
    server.set_aircraft_ops(Arc::clone(&aircraft) as Arc<dyn openefb_server::AircraftOps>);

    let mut state = SimState {
        connected: true,
        running: true,
        title: Some("Adapter Aircraft".to_owned()),
        aircraft_folder: Some(folder.to_owned()),
        ..SimState::default()
    };
    state.location.on_ground = true;
    state.location.engines_running = vec![false, false];
    state.updated_at = Some(SystemTime::now());
    server.publish_sim_state(state);
    (server, aircraft)
}

/// A mock of the GraphQL service of the Fenix aircraft.
struct MockFenix {
    address: SocketAddr,
}

impl MockFenix {
    /// Starts a service that answers a request with the body of the first
    /// rule that names the request.
    fn start(rules: Vec<(String, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock Fenix service");
        let address = listener.local_addr().expect("mock Fenix service address");

        std::thread::spawn(move || loop {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            let mut expected = 0_usize;
            loop {
                let read = match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(_) => break,
                };
                request.extend_from_slice(&buffer[..read]);
                let Some(separator) = request.windows(4).position(|window| window == b"\r\n\r\n")
                else {
                    continue;
                };
                if expected == 0 {
                    let headers =
                        String::from_utf8_lossy(&request[..separator]).to_ascii_lowercase();
                    expected = headers
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                }
                if request.len() >= separator + 4 + expected {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&request).into_owned();
            let body = rules
                .iter()
                .find(|(needle, _)| text.contains(needle.as_str()))
                .map(|(_, body)| body.clone())
                .unwrap_or_else(|| r#"{"errors":[{"message":"unknown query"}]}"#.to_owned());
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        });

        Self { address }
    }
}

#[test]
fn rounds_the_fuel_of_the_comm_bus_away_from_zero() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "ini-a380-aircraft");
    let token = shell_token(&server);

    // The original rounds the amount of the fuel away from zero, while the
    // rest of the connector rounds to the nearest even number.
    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1000.5, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(
        body["commBusPayload"],
        serde_json::json!({ "EventName": 0, "FuelAmount": 1001 })
    );

    let events = aircraft.comm_bus_events();
    assert_eq!(events.len(), 1);
    assert_eq!(
        String::from_utf8_lossy(&events[0].2),
        r#"{"EventName":0,"FuelAmount":1001}"#
    );

    server.shutdown();
}

/// A tiny HTTP/1.1 mock of the public service of SimBrief.
///
/// The service answers the plan of the pilot in the format of JSON and in
/// the format of XML, so the mock inspects the query of the request.
struct MockSimBrief {
    address: SocketAddr,
}

impl MockSimBrief {
    /// Starts a service that answers the two documents of the plan.
    fn start(json_body: &str, xml_body: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock service");
        let address = listener.local_addr().expect("mock service address");

        let json_body = json_body.to_owned();
        let xml_body = xml_body.to_owned();
        std::thread::spawn(move || loop {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let read = match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(_) => break,
                };
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&request).into_owned();
            let (body, content_type) = if text.contains("json=1") {
                (json_body.clone(), "application/json")
            } else {
                (xml_body.clone(), "application/xml")
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        });

        Self { address }
    }
}

/// Writes the settings of a pilot that configured an account of SimBrief.
fn write_simbrief_settings(app_data: &Path, user_id: &str, simbrief_id: &str) {
    let settings = serde_json::json!({
        "root": { "loggedInUserID": user_id },
        user_id: { "index": { "simbriefID": simbrief_id } },
    });
    fs::write(
        app_data.join("Settings.json"),
        serde_json::to_vec(&settings).expect("the settings document"),
    )
    .expect("write the settings file");
}

/// The plan of SimBrief that the import into the Fenix aircraft uses.
const FENIX_SIMBRIEF_PLAN_JSON: &str = r#"{"params":{"request_id":"plan-42","units":"kgs"},
  "weights":{"pax_count_actual":4,"cargo":1200},"fuel":{"plan_ramp":9500}}"#;

/// The document of XML of the plan that the import into the Fenix aircraft
/// uses.
const FENIX_SIMBRIEF_PLAN_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?><SimBrief><params><request_id>plan-42</request_id></params></SimBrief>"#;

/// A double of the hidden electronic flight bag of the Fenix aircraft.
///
/// The double records the calls of the route, so that the tests can see
/// that the route opened the electronic flight bag of the aircraft and
/// clicked the control of the import.
struct FakeFenixEfb {
    calls: std::sync::Mutex<Vec<String>>,
    failures: std::sync::Mutex<Vec<String>>,
}

impl FakeFenixEfb {
    /// Builds a double.
    fn new() -> Self {
        Self {
            calls: std::sync::Mutex::new(Vec::new()),
            failures: std::sync::Mutex::new(Vec::new()),
        }
    }
}

impl openefb_server::FenixEfbImporter for FakeFenixEfb {
    fn start_import<'a>(
        &'a self,
        expected_aircraft_type: &'a str,
        _deadline: std::time::Duration,
    ) -> openefb_server::fenix_efb::FenixEfbFuture<'a, Result<(), openefb_server::FenixEfbError>>
    {
        let mut calls = self.calls.lock().expect("the calls of the double");
        calls.push(format!("start:{expected_aircraft_type}"));
        let failures = self
            .failures
            .lock()
            .expect("the failures of the double")
            .clone();
        Box::pin(async move {
            if failures.iter().any(|failure| failure == "start") {
                return Err(openefb_server::FenixEfbError::failed(
                    "the hidden Fenix EFB refused the import.",
                ));
            }
            Ok(())
        })
    }

    fn retry_import<'a>(
        &'a self,
    ) -> openefb_server::fenix_efb::FenixEfbFuture<'a, Result<(), openefb_server::FenixEfbError>>
    {
        let mut calls = self.calls.lock().expect("the calls of the double");
        calls.push("retry".to_owned());
        Box::pin(async move { Ok(()) })
    }

    fn finish(&self) {
        let mut calls = self.calls.lock().expect("the calls of the double");
        calls.push("finish".to_owned());
    }
}

/// The answers of the service of the Fenix aircraft for the import of the
/// plan of SimBrief.
///
/// The service answers the type of the aircraft, the capacity of its cabin,
/// the account of SimBrief and the booking of its cabin.
///
/// The original reads the booking of the cabin twice: once before it starts
/// the import and once while it waits for the booking to settle. The query
/// of the first read names only the plan and the seats, while the query of
/// the second read names the number of the planned passengers as well, so
/// the double answers the two reads with a different plan.
fn fenix_import_answers(
    previous_plan: &str,
    applied_plan: &str,
    seats: &str,
) -> Vec<(String, String)> {
    vec![
        (
            "mutation SetSetting".to_owned(),
            r#"{"data":{"settings":{"setSetting":{"success":true}}}}"#.to_owned(),
        ),
        (
            "fenix.efb.aircraft.type".to_owned(),
            r#"{"data":{"dataRef":{"type":{"value":"A320"}}}}"#.to_owned(),
        ),
        (
            "EfbxPassengerCapacity".to_owned(),
            r#"{"data":{"dataRef":{"z1":{"value":"1"},"z2":{"value":"1"},"z3":{"value":"1"},"z4":{"value":"1"}}}}"#
                .to_owned(),
        ),
        (
            "fenix.efb.ui.plannedPassengerCount".to_owned(),
            format!(
                r#"{{"data":{{"dataRef":{{"id":{{"value":"{applied_plan}"}},"p":{{"value":4}},"seats":{{"value":"{seats}"}}}}}}}}"#
            ),
        ),
        (
            "fenix.efb.passengers.booked.string".to_owned(),
            format!(
                r#"{{"data":{{"dataRef":{{"id":{{"value":"{previous_plan}"}},"seats":{{"value":"{seats}"}}}}}}}}"#
            ),
        ),
        (
            "writeString".to_owned(),
            r#"{"data":{"dataRef":{"writeString":true}}}"#.to_owned(),
        ),
    ]
}

/// Starts a server that believes that a Fenix aircraft is loaded and that
/// holds the plan of SimBrief.
fn start_with_fenix_aircraft(
    frontend: &TestFrontend,
    answers: Vec<(String, String)>,
) -> (openefb_server::ServerHandle, Arc<FakeFenixEfb>) {
    let (server, _aircraft) = start_with_adapter_aircraft(frontend, "fenix");
    let app_data = test_app_data();
    write_simbrief_settings(&app_data, "42", "pilot");
    server.set_app_data_root(Some(app_data.clone()));

    let service = MockSimBrief::start(FENIX_SIMBRIEF_PLAN_JSON, FENIX_SIMBRIEF_PLAN_XML);
    server.set_simbrief_fetcher_url(Some(format!(
        "http://{}/api/xml.fetcher.php",
        service.address
    )));
    let refresh = http_post(
        server.local_addr,
        "/efbx/simbrief/refresh",
        &[("X-EFBX-Access", &shell_token(&server))],
        b"{}",
    );
    assert_eq!(refresh.status, 200);

    let fenix = MockFenix::start(answers);
    server.set_fenix_graphql_url(Some(format!("http://{}/graphql", fenix.address)));
    let importer = Arc::new(FakeFenixEfb::new());
    server.set_fenix_efb_importer(Some(
        Arc::clone(&importer) as Arc<dyn openefb_server::FenixEfbImporter>
    ));
    (server, importer)
}

#[test]
fn refuses_the_import_of_the_plan_of_simbrief_from_another_origin() {
    let frontend = TestFrontend::create();
    let (mut server, _importer) = start_with_fenix_aircraft(
        &frontend,
        fenix_import_answers("plan-1", "plan-42", "true,true,true,true"),
    );
    let token = shell_token(&server);

    // The connector refuses every request of another origin before the
    // route sees it, so the check of the route never runs.
    let response = http_post(
        server.local_addr,
        "/efbx/fenix/simbrief/apply",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", "http://example.invalid"),
        ],
        b"{}",
    );
    assert_eq!(response.status, 403);
    assert_eq!(response.header("x-efbx-access-error"), Some("cross_origin"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid import JSON");
    assert_eq!(body["error"], serde_json::json!("access_denied"));

    server.shutdown();
}

#[test]
fn refuses_the_import_of_a_plan_of_another_account_of_simbrief() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix");
    let app_data = test_app_data();
    write_simbrief_settings(&app_data, "42", "pilot");
    server.set_app_data_root(Some(app_data));
    let service = MockSimBrief::start(FENIX_SIMBRIEF_PLAN_JSON, FENIX_SIMBRIEF_PLAN_XML);
    server.set_simbrief_fetcher_url(Some(format!(
        "http://{}/api/xml.fetcher.php",
        service.address
    )));
    let token = shell_token(&server);
    let refresh = http_post(
        server.local_addr,
        "/efbx/simbrief/refresh",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(refresh.status, 200);

    // The pilot changes the account of SimBrief after the plan was
    // downloaded, so the plan belongs to another account.
    let app_data = test_app_data();
    write_simbrief_settings(&app_data, "42", "another-pilot");
    server.set_app_data_root(Some(app_data));

    let response = http_post(
        server.local_addr,
        "/efbx/fenix/simbrief/apply",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid import JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("simbrief_cache_account_mismatch")
    );

    server.shutdown();
}

/// A scripted answer of the mock repository of efbX.
struct MockReply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl MockReply {
    /// An answer with a body of bytes and with extra headers.
    fn bytes(status: u16, headers: &[(&str, &str)], body: Vec<u8>) -> Self {
        Self {
            status,
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            body,
        }
    }
}

/// A tiny HTTP/1.1 mock of the repository of the packages of efbX.
///
/// The mock answers one request per connection with a scripted answer and
/// records the requests that it received, so that the test can assert on
/// them after the route answered.
struct MockRepository {
    address: SocketAddr,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}

impl MockRepository {
    fn start(replies: Vec<MockReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock repository");
        let address = listener.local_addr().expect("mock repository address");
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));

        let recorded = Arc::clone(&requests);
        std::thread::spawn(move || {
            for reply in replies {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let request = read_request(&mut stream);
                if let Ok(mut recorded) = recorded.lock() {
                    recorded.push(request);
                }
                let mut head = format!(
                    "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    reply.status,
                    reason_phrase(reply.status),
                    reply.body.len()
                );
                for (name, value) in &reply.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                head.push_str("\r\n");
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&reply.body);
            }
        });

        Self { address, requests }
    }

    fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .map(|requests| requests.clone())
            .unwrap_or_default()
    }
}

/// Builds a package of an application, the way the repository publishes it.
///
/// Every file of the package lives in the folder of the application.
fn app_package(folder_name: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for (relative, bytes) in files {
        writer
            .start_file(format!("{folder_name}/{relative}"), options)
            .expect("start the file of the package");
        writer
            .write_all(bytes)
            .expect("write the file of the package");
    }
    writer
        .finish()
        .expect("finish the package of the application")
        .into_inner()
}

/// Waits for the installation that runs in the background to finish.
fn wait_for_the_install(server: &openefb_server::ServerHandle, token: &str) -> serde_json::Value {
    for _ in 0..300 {
        let response = http_request(
            server.local_addr,
            "GET",
            "/efbx/apps/install/status",
            &[("X-EFBX-Access", token)],
        );
        assert_eq!(response.status, 200);
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid status JSON");
        if body["Active"] == serde_json::json!(false) {
            return body;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the installation did not finish");
}

#[test]
fn refuses_a_package_that_does_not_match_its_hash() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    server.set_app_stream(Some("public".to_owned()));
    let token = shell_token(&server);

    let files: Vec<(&str, &[u8])> = vec![("app.bin", b"the archive of the application")];
    let service = MockRepository::start(vec![MockReply::bytes(
        200,
        &[("X-efbX-App-Hash", &"0".repeat(64))],
        app_package("eBrief", &files),
    )]);
    server.set_app_repository_origin(Some(format!("http://{}/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/apps/install",
        &[("X-EFBX-Access", &token)],
        br#"{"folderName":"eBrief","repoId":"EBRIEF"}"#,
    );
    assert_eq!(response.status, 202);

    // The original refuses the package that does not match the hash that the
    // repository published and does not try it again.
    let status = wait_for_the_install(&server, &token);
    assert_eq!(status["Succeeded"], serde_json::json!(false));
    assert_eq!(status["Stage"], serde_json::json!("Failed"));
    assert!(status["Error"]
        .as_str()
        .expect("the error of the installation")
        .contains("does not match its published hash"));
    assert_eq!(service.requests().len(), 1);

    server.shutdown();
}

#[test]
fn refuses_a_package_that_leaves_the_folder_of_the_application() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    server.set_app_stream(Some("public".to_owned()));
    let token = shell_token(&server);

    let service = MockRepository::start(vec![MockReply::bytes(
        200,
        &[("X-efbX-App-Hash", &"0".repeat(64))],
        app_package("../escape", &[("app.bin", b"the archive")]),
    )]);
    server.set_app_repository_origin(Some(format!("http://{}/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/apps/install",
        &[("X-EFBX-Access", &token)],
        br#"{"folderName":"eBrief","repoId":"EBRIEF"}"#,
    );
    assert_eq!(response.status, 202);

    let status = wait_for_the_install(&server, &token);
    assert_eq!(status["Succeeded"], serde_json::json!(false));
    assert!(status["Error"]
        .as_str()
        .expect("the error of the installation")
        .contains("Unexpected path inside app package."));

    server.shutdown();
}

#[test]
fn keeps_the_order_of_the_applications_on_the_disk() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_app_stream(Some("public".to_owned()));
    server
        .apply_session(
            &test_session(),
            &[
                AppCatalogueEntry::new("EBRIEF", "eBrief"),
                AppCatalogueEntry::new("WGE2Y4D", "routemanual"),
            ],
        )
        .expect("apply the test session");
    let token = shell_token(&server);

    // The port has no address of the backend of efbX, so it keeps the order
    // of the pilot in the draft of the account.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/reorder",
        &[("X-EFBX-Access", &token)],
        br#"{"appOrder":["WGE2Y4D"]}"#,
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.body, br#"{"reordered":true}"#);

    let draft: serde_json::Value = serde_json::from_slice(
        &fs::read(app_data.join("app-order-public.pending.json")).expect("the draft of the order"),
    )
    .expect("valid draft JSON");
    assert_eq!(draft["BaseOrder"][0], serde_json::json!("EBRIEF"));
    assert_eq!(draft["Order"][0], serde_json::json!("WGE2Y4D"));
    assert_eq!(draft["Order"][1], serde_json::json!("EBRIEF"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_order_of_the_applications_without_a_verified_session() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"accessCode":"stored-access-token"}}"#,
    )
    .expect("write the settings file");
    let token = shell_token(&server);

    // The original refuses an order that it cannot verify with the account.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/reorder",
        &[("X-EFBX-Access", &token)],
        br#"{"appOrder":["EBRIEF"]}"#,
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("app_reorder_unavailable"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[tokio::test]
async fn downloads_and_verifies_the_installer_of_the_update() {
    let installer = b"MZthe installer of the update";
    let digest = sha256_hex_uppercase(installer);
    let service = MockRepository::start(vec![MockReply::bytes(200, &[], installer.to_vec())]);

    let path = openefb_server::download_installer(
        &format!("http://{}/efbX_Updater_1.2.0.exe", service.address),
        "1.2.0",
        Some(&digest),
        Some(installer.len() as i64),
    )
    .await
    .expect("the installer of the update");

    // The original names the file of the installer after the version and
    // keeps it in the temporary folder of efbX.
    assert!(path.starts_with(std::env::temp_dir().join("efbX").join("updates")));
    assert!(path
        .file_name()
        .expect("the name of the installer")
        .to_string_lossy()
        .starts_with("efbX_Updater_1.2.0"));
    assert_eq!(fs::read(&path).expect("the installer"), installer.to_vec());
}

#[tokio::test]
async fn refuses_an_installer_that_does_not_match_the_manifest() {
    let installer = b"MZthe installer of the update";

    // The original refuses the installer whose digest does not match the
    // manifest of the release.
    let service = MockRepository::start(vec![MockReply::bytes(200, &[], installer.to_vec())]);
    let error = openefb_server::download_installer(
        &format!("http://{}/efbX_Updater_1.2.0.exe", service.address),
        "1.2.0",
        Some(&"a".repeat(64)),
        Some(installer.len() as i64),
    )
    .await
    .expect_err("the installer is refused");
    assert_eq!(
        error.to_string(),
        "Downloaded updater hash does not match the release manifest."
    );

    // The original refuses the installer whose size does not match the
    // manifest of the release.
    let service = MockRepository::start(vec![MockReply::bytes(200, &[], installer.to_vec())]);
    let error = openefb_server::download_installer(
        &format!("http://{}/efbX_Updater_1.2.0.exe", service.address),
        "1.2.0",
        None,
        Some(installer.len() as i64 + 1),
    )
    .await
    .expect_err("the installer is refused");
    assert_eq!(
        error.to_string(),
        "Update download size does not match the release manifest."
    );
}

#[tokio::test]
async fn refuses_an_installer_that_is_not_an_executable() {
    // The original refuses the file that does not start with the signature
    // of a Windows executable.
    let service = MockRepository::start(vec![MockReply::bytes(
        200,
        &[],
        b"not an executable".to_vec(),
    )]);
    let error = openefb_server::download_installer(
        &format!("http://{}/efbX_Updater_1.2.0.exe", service.address),
        "1.2.0",
        None,
        None,
    )
    .await
    .expect_err("the installer is refused");
    assert_eq!(
        error.to_string(),
        "Downloaded updater is not a Windows executable."
    );
}

/// A session of an account that holds the Premium Apps entitlement.
fn premium_session() -> AuthenticatedSession {
    AuthenticatedSession {
        access_token: "stored-access-token".to_owned(),
        refresh_token: None,
        user_id: "12345".to_owned(),
        aes_key_base64: None,
        username: "tester".to_owned(),
        email: "tester@example.invalid".to_owned(),
        first_name: "Test".to_owned(),
        last_name: "User".to_owned(),
        image: String::new(),
        premium: true,
        founder: false,
        developer: false,
        device_identity: "a".repeat(64),
    }
}

#[test]
fn refuses_a_path_of_the_tiles_that_leaves_the_folder() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    for path in [
        "/efbx/tiles/other/airport.pmtiles",
        "/efbx/tiles/pmtiles3/airport.pmtiles.txt",
        "/efbx/tiles/pmtiles3/../secret.pmtiles",
    ] {
        let response = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
        assert_eq!(response.status, 400, "the path {path}");
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        assert_eq!(
            body["error"],
            serde_json::json!("Invalid tile archive path")
        );
    }

    server.shutdown();
}

#[test]
fn refuses_the_usage_of_the_applications_of_another_origin() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/analytics/app-active",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", "https://example.invalid"),
        ],
        br#"{"appID":"eBrief","source":"openApp"}"#,
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));

    server.shutdown();
}

/// The airports of the flight of the pilot in the tests.
fn tracked_flight_airports() -> Vec<openefb_server::AirportLookupItem> {
    vec![
        openefb_server::AirportLookupItem {
            ident: "EDMM".to_owned(),
            iata_code: Some("MUC".to_owned()),
            name: Some("Munich Airport".to_owned()),
            municipality: Some("Munich".to_owned()),
            iso_country: Some("DE".to_owned()),
            iso_region: Some("BY".to_owned()),
            airport_type: Some("large_airport".to_owned()),
            latitude_deg: 48.3538,
            longitude_deg: 11.7861,
        },
        openefb_server::AirportLookupItem {
            ident: "EDDF".to_owned(),
            iata_code: Some("FRA".to_owned()),
            name: Some("Frankfurt Airport".to_owned()),
            municipality: Some("Frankfurt".to_owned()),
            iso_country: Some("DE".to_owned()),
            iso_region: Some("HE".to_owned()),
            airport_type: Some("large_airport".to_owned()),
            latitude_deg: 50.0379,
            longitude_deg: 8.5622,
        },
    ]
}

/// The position of the airport of Munich.
const MUNICH: (f64, f64) = (48.3538, 11.7861);

/// The position of the airport of Frankfurt.
const FRANKFURT: (f64, f64) = (50.0379, 8.5622);

/// Publishes one moment of the flight of the pilot.
fn publish_moment(
    server: &openefb_server::ServerHandle,
    moment: SystemTime,
    position: (f64, f64),
    altitude_ft: f64,
    ground_speed_kt: f64,
    on_ground: bool,
    engines_running: Vec<bool>,
) {
    server.publish_sim_state(
        FlightMoment {
            utc: moment,
            latitude: position.0,
            longitude: position.1,
            altitude_ft,
            ground_speed_kt,
            on_ground,
            vertical_speed_fps: 0.0,
            engines_running,
        }
        .state(),
    );
}

/// Flies the aircraft of the pilot from Munich to Frankfurt.
///
/// The original needs the push-back, the take-off, the landing and the
/// arrival before it writes the flight of the pilot into the logbook of the
/// account.
fn fly_the_flight_of_the_pilot(server: &openefb_server::ServerHandle, start: SystemTime) {
    // The push-back needs five seconds of a speed above two knots.
    publish_moment(server, start, MUNICH, 0.0, 0.0, true, vec![true, true]);
    publish_moment(
        server,
        start + Duration::from_secs(1),
        MUNICH,
        0.0,
        10.0,
        true,
        vec![true, true],
    );
    publish_moment(
        server,
        start + Duration::from_secs(6),
        MUNICH,
        0.0,
        10.0,
        true,
        vec![true, true],
    );
    publish_moment(
        server,
        start + Duration::from_secs(10),
        MUNICH,
        0.0,
        60.0,
        true,
        vec![true, true],
    );

    // The take-off needs two seconds of a speed that may be in the air.
    publish_moment(
        server,
        start + Duration::from_secs(15),
        MUNICH,
        1_000.0,
        250.0,
        false,
        vec![true, true],
    );
    publish_moment(
        server,
        start + Duration::from_secs(18),
        MUNICH,
        3_000.0,
        280.0,
        false,
        vec![true, true],
    );

    // The cruise from Munich to Frankfurt.
    for step in 1..=8 {
        let share = step as f64 / 8.0;
        let latitude = MUNICH.0 + (FRANKFURT.0 - MUNICH.0) * share;
        let longitude = MUNICH.1 + (FRANKFURT.1 - MUNICH.1) * share;
        publish_moment(
            server,
            start + Duration::from_secs(18 + 150 * step),
            (latitude, longitude),
            20_000.0,
            450.0,
            false,
            vec![true, true],
        );
    }

    // The landing needs three seconds on the ground.
    publish_moment(
        server,
        start + Duration::from_secs(1_340),
        FRANKFURT,
        0.0,
        30.0,
        true,
        vec![true, true],
    );
    publish_moment(
        server,
        start + Duration::from_secs(1_344),
        FRANKFURT,
        0.0,
        20.0,
        true,
        vec![true, true],
    );

    // The arrival needs twenty seconds below one knot.
    publish_moment(
        server,
        start + Duration::from_secs(1_350),
        FRANKFURT,
        0.0,
        0.0,
        true,
        vec![true, true],
    );
    publish_moment(
        server,
        start + Duration::from_secs(1_372),
        FRANKFURT,
        0.0,
        0.0,
        true,
        vec![true, true],
    );

    // The end of the flight needs one second with every engine stopped.
    publish_moment(
        server,
        start + Duration::from_secs(1_376),
        FRANKFURT,
        0.0,
        0.0,
        true,
        vec![false, false],
    );
    publish_moment(
        server,
        start + Duration::from_secs(1_378),
        FRANKFURT,
        0.0,
        0.0,
        true,
        vec![false, false],
    );
}

/// The path of the recovery file of the flight of the pilot.
fn recovery_file(app_data: &Path) -> PathBuf {
    app_data.join("Flights").join("current_flight_state.json")
}

/// The JSON of a flight of the pilot that ended while the connector was not
/// running.
fn ended_flight_json(id: &str) -> serde_json::Value {
    serde_json::json!({
        "Id": id,
        "AircraftTitle": "A320",
        "StartedUtc": "2024-05-04T12:00:00.0000000Z",
        "CompletedUtc": "2024-05-04T13:00:00.0000000Z",
        "OutUtc": "2024-05-04T12:00:00.0000000Z",
        "OffUtc": "2024-05-04T12:10:00.0000000Z",
        "OnUtc": "2024-05-04T12:50:00.0000000Z",
        "InUtc": "2024-05-04T13:00:00.0000000Z",
        "OutLatLon": [MUNICH.0, MUNICH.1],
        "InLatLon": [FRANKFURT.0, FRANKFURT.1],
        "OutIcao": "EDMM",
        "InIcao": "EDDF",
        "MaxEnginesRun": 2,
        "Status": "completed",
        "flightPhase": "onGround",
        "Samples": [
            {
                "Utc": "2024-05-04T12:00:00.0000000Z",
                "Lat": MUNICH.0,
                "Lon": MUNICH.1,
                "AltFt": 0.0,
                "GroundSpeedKt": 0.0,
                "OnGround": true,
                "VSFPM": 0.0
            },
            {
                "Utc": "2024-05-04T12:10:00.0000000Z",
                "Lat": MUNICH.0 + 0.5,
                "Lon": MUNICH.1 + 0.5,
                "AltFt": 10_000.0,
                "GroundSpeedKt": 280.0,
                "OnGround": false,
                "VSFPM": 0.0
            },
            {
                "Utc": "2024-05-04T12:50:00.0000000Z",
                "Lat": FRANKFURT.0,
                "Lon": FRANKFURT.1,
                "AltFt": 0.0,
                "GroundSpeedKt": 30.0,
                "OnGround": true,
                "VSFPM": 0.0
            }
        ],
        "landingEvents": [
            {
                "Utc": "2024-05-04T12:50:00.0000000Z",
                "RateFpm": 120.0,
                "LatLon": [FRANKFURT.0, FRANKFURT.1],
                "InTouchdownZone": true
            }
        ]
    })
}

#[test]
fn writes_the_flight_of_the_pilot_into_the_recovery_file() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_airport_lookup(tracked_flight_airports());

    // The original writes the flight of the pilot into its recovery file, so
    // that the flight survives a crash of the connector.
    let start = SystemTime::now() - Duration::from_secs(7_200);
    publish_moment(&server, start, MUNICH, 0.0, 0.0, true, vec![true, true]);
    publish_moment(
        &server,
        start + Duration::from_secs(1),
        MUNICH,
        0.0,
        10.0,
        true,
        vec![true, true],
    );
    publish_moment(
        &server,
        start + Duration::from_secs(6),
        MUNICH,
        0.0,
        10.0,
        true,
        vec![true, true],
    );
    publish_moment(
        &server,
        start + Duration::from_secs(15),
        MUNICH,
        1_000.0,
        250.0,
        false,
        vec![true, true],
    );
    publish_moment(
        &server,
        start + Duration::from_secs(18),
        MUNICH,
        3_000.0,
        280.0,
        false,
        vec![true, true],
    );
    // The original writes the recovery file every five seconds.
    publish_moment(
        &server,
        start + Duration::from_secs(20),
        MUNICH,
        3_500.0,
        280.0,
        false,
        vec![true, true],
    );

    let state = recovery_file(&app_data);
    assert!(
        state.is_file(),
        "the recovery file of the flight of the pilot"
    );
    let content = fs::read_to_string(&state).expect("read the recovery file");
    let flight: serde_json::Value = serde_json::from_str(&content).expect("valid recovery JSON");
    assert_eq!(flight["Status"], serde_json::json!("airborne"));
    assert_eq!(flight["AircraftTitle"], serde_json::json!("A320"));
    assert!(!flight["Id"].as_str().unwrap_or_default().is_empty());
    assert!(!flight["StartedUtc"].as_str().unwrap_or_default().is_empty());

    // The original removes the recovery files when the flight of the pilot is
    // in the logbook of the account.
    fly_the_flight_of_the_pilot(&server, start);
    assert!(
        !state.exists(),
        "the recovery file of the flight that ended"
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn follows_the_flight_of_the_pilot_after_a_crash() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_airport_lookup(tracked_flight_airports());
    let token = shell_token(&server);

    let start = SystemTime::now() - Duration::from_secs(7_200);
    publish_moment(&server, start, MUNICH, 0.0, 0.0, true, vec![true, true]);
    publish_moment(
        &server,
        start + Duration::from_secs(1),
        MUNICH,
        0.0,
        10.0,
        true,
        vec![true, true],
    );
    publish_moment(
        &server,
        start + Duration::from_secs(6),
        MUNICH,
        0.0,
        10.0,
        true,
        vec![true, true],
    );
    publish_moment(
        &server,
        start + Duration::from_secs(15),
        MUNICH,
        1_000.0,
        250.0,
        false,
        vec![true, true],
    );
    publish_moment(
        &server,
        start + Duration::from_secs(18),
        MUNICH,
        3_000.0,
        280.0,
        false,
        vec![true, true],
    );
    // The original writes the recovery file every five seconds.
    publish_moment(
        &server,
        start + Duration::from_secs(20),
        MUNICH,
        3_500.0,
        280.0,
        false,
        vec![true, true],
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/current",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid flight JSON");
    let flight_id = body["Id"]
        .as_str()
        .expect("the identifier of the flight")
        .to_owned();

    // The connector crashes before the flight of the pilot ends.
    server.shutdown();

    // The original follows the flight of the pilot again when it starts.
    let mut server = frontend.start();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_airport_lookup(tracked_flight_airports());
    let token = shell_token(&server);
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/current",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid flight JSON");
    assert_eq!(body["Id"], serde_json::json!(flight_id));
    assert_eq!(body["Status"], serde_json::json!("airborne"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn writes_the_flight_that_ended_during_the_crash_into_the_logbook() {
    let frontend = TestFrontend::create();
    let app_data = test_app_data();
    let flight_id = "20240504_120000_a320";

    // The original writes the flight that had already ended into the
    // recovery file, when the logbook of the account does not accept it.
    let state = recovery_file(&app_data);
    fs::create_dir_all(state.parent().expect("the folder of the recovery file"))
        .expect("create the folder of the recovery file");
    fs::write(
        &state,
        serde_json::to_vec_pretty(&ended_flight_json(flight_id)).expect("valid recovery JSON"),
    )
    .expect("write the recovery file");

    let mut server = frontend.start();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    // The entry of the logbook names the airports of the flight, so the
    // flight waits for the lookup of the airports.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid logbook JSON");
    assert!(body
        .as_array()
        .expect("the entries of the logbook")
        .is_empty());

    // The original writes the flight into the logbook of the account when the
    // airports of the account are known.
    server.set_airport_lookup(tracked_flight_airports());
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid logbook JSON");
    let entries = body.as_array().expect("the entries of the logbook");
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0]["notes"],
        serde_json::json!(format!("trackedFlightId:{flight_id}"))
    );
    assert_eq!(entries[0]["departure"], serde_json::json!("EDMM"));
    assert_eq!(entries[0]["arrival"], serde_json::json!("EDDF"));

    // The original removes the recovery files when the flight of the pilot is
    // in the logbook of the account.
    assert!(
        !state.exists(),
        "the recovery file of the flight that ended"
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn keeps_the_access_code_of_the_sign_in_of_the_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/auth",
        &[("X-EFBX-Access", &token)],
        br#"{"token":"fresh-access-code","refresh_token":"fresh-refresh","remember":"true"}"#,
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("text/plain"));
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Access token saved. Restarting app..."
    );

    let settings: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(app_data.join("Settings.json")).expect("read"))
            .expect("valid settings JSON");
    assert_eq!(
        settings["root"]["accessCode"],
        serde_json::json!("fresh-access-code")
    );
    assert_eq!(
        settings["root"]["refreshToken"],
        serde_json::json!("fresh-refresh")
    );
    assert_eq!(settings["root"]["temp_refreshToken"], serde_json::json!(""));

    // The original starts the application again, so that the session of the
    // account uses the new access code.
    assert!(server.has_gui_command());

    // The original keeps the token of the renewal only while the pilot does
    // not ask the connector to remember it.
    let response = http_post(
        server.local_addr,
        "/auth",
        &[("X-EFBX-Access", &token)],
        br#"{"token":"another-access-code","refresh_token":"temporary-refresh"}"#,
    );
    assert_eq!(response.status, 200);
    let settings: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(app_data.join("Settings.json")).expect("read"))
            .expect("valid settings JSON");
    assert_eq!(
        settings["root"]["accessCode"],
        serde_json::json!("another-access-code")
    );
    assert_eq!(
        settings["root"]["temp_refreshToken"],
        serde_json::json!("temporary-refresh")
    );
    assert_eq!(settings["root"]["refreshToken"], serde_json::json!(""));

    // The original refuses the body without a token.
    let response = http_post(
        server.local_addr,
        "/auth",
        &[("X-EFBX-Access", &token)],
        br#"{"refresh_token":"a-refresh"}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing 'token' in JSON."
    );

    // The original refuses the body that is not a document of JSON.
    let response = http_post(
        server.local_addr,
        "/auth",
        &[("X-EFBX-Access", &token)],
        b"not json",
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Invalid JSON format."
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn answers_the_magnetic_track_of_the_legs() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original answers the magnetic track of every leg of the flight.
    let response = http_post(
        server.local_addr,
        "/efbx/navigation/magnetictrack",
        &[("X-EFBX-Access", &token)],
        br#"{"legs":[{"latitude":51.4778,"longitude":-0.0015,"altitudeFeet":35000,"date":"2026-06-01","trueTrack":90}]}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["ok"], serde_json::json!(true));
    assert_eq!(body["model"], serde_json::json!("WMM2025"));
    let result = &body["results"][0];
    assert_eq!(result["index"], serde_json::json!(0));
    assert_eq!(result["trueTrack"], serde_json::json!(90.0));
    // The original answers the magnetic track of the leg of Heathrow with the
    // declination of the model of 2025, which is 1.1701 degrees to the east.
    assert_eq!(result["declination"], serde_json::json!(1.1701));
    assert_eq!(result["magneticTrack"], serde_json::json!(88.8299));
    assert_eq!(
        result["magneticTrackRounded"],
        serde_json::json!(89),
        "{result:?}"
    );
    assert!(result["declination"].as_f64().is_some());
    assert!(
        result["variation"]
            .as_str()
            .is_some_and(|variation| variation.ends_with('E') || variation.ends_with('W')),
        "the variation: {result:?}"
    );

    // The original refuses the legs that it may not answer.
    let response = http_post(
        server.local_addr,
        "/efbx/navigation/magnetictrack",
        &[("X-EFBX-Access", &token)],
        br#"{"legs":[]}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Supply between 1 and 500 legs.")
    );

    // The original refuses the place that lies outside of the world.
    let response = http_post(
        server.local_addr,
        "/efbx/navigation/magnetictrack",
        &[("X-EFBX-Access", &token)],
        br#"{"legs":[{"latitude":200.0,"longitude":0.0,"altitudeFeet":1000,"date":"2026-06-01","trueTrack":90}]}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Invalid values for leg 1. Latitude must be -90..90, longitude -180..180, and altitude -2,000..100,000 ft.")
    );

    // The original refuses the moment that the model does not know.
    let response = http_post(
        server.local_addr,
        "/efbx/navigation/magnetictrack",
        &[("X-EFBX-Access", &token)],
        br#"{"legs":[{"latitude":51.0,"longitude":0.0,"altitudeFeet":1000,"date":"2024-06-01","trueTrack":90}]}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!(
            "Invalid date for leg 1. WMM2025 accepts ISO dates from 2025-01-01 through 2029-12-31."
        )
    );

    server.shutdown();
}
