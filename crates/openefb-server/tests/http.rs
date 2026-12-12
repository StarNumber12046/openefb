use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use openefb_server::{spawn_server, AppCatalogueEntry, ServerConfig};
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
        .set_read_timeout(Some(Duration::from_secs(5)))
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
fn serves_health_and_status_endpoints() {
    let mut server = spawn_server(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().expect("valid test address"),
        app_name: "OpenEFB Test",
        app_version: "test-version",
        frontend_root: None,
    })
    .expect("start test server");

    let health = http_get(server.local_addr, "/openefb/health");
    assert_eq!(health.status, 200);
    assert!(String::from_utf8_lossy(&health.body).contains("\"status\":\"ok\""));

    let status = http_get(server.local_addr, "/openefb/status");
    assert_eq!(status.status, 200);
    let status_body = String::from_utf8_lossy(&status.body);
    assert!(status_body.contains("\"app\":\"OpenEFB Test\""));
    assert!(status_body.contains("\"version\":\"test-version\""));

    server.shutdown();
}

#[test]
fn serves_frontend_files_with_the_original_cache_policies() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    assert_eq!(index.status, 200);
    let index_body = String::from_utf8_lossy(&index.body);
    assert!(index_body.contains("<html>"));
    assert!(index_body.contains("shell</html>"));
    assert!(index_body.contains("<script data-efbx-api-bootstrap>"));
    assert!(index_body.contains("const token = \"shell."));
    assert_eq!(
        index.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        index.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(index.header("pragma"), Some("no-cache"));
    assert_eq!(index.header("expires"), Some("0"));
    assert_eq!(index.header("referrer-policy"), Some("same-origin"));
    assert!(index
        .header("set-cookie")
        .is_some_and(|cookie| cookie.starts_with("EFBX-Resources=resources.")));
    assert_eq!(index.header("x-efbx-cache-mode"), None);

    let login = http_get(server.local_addr, "/index_login.html");
    assert_eq!(login.status, 200);
    assert_eq!(login.body, b"<html>login</html>");
    assert_eq!(login.header("content-type"), Some("text/html"));
    assert_eq!(login.header("cache-control"), Some("public, max-age=3600"));
    assert_eq!(login.header("x-efbx-cache-mode"), Some("static-1h"));

    let css = http_get(server.local_addr, "/site.css");
    assert_eq!(css.status, 200);
    assert_eq!(css.header("content-type"), Some("text/css"));
    assert_eq!(
        css.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(css.header("pragma"), Some("no-cache"));
    assert_eq!(
        css.header("x-efbx-cache-mode"),
        Some("dynamic-asset-no-cache")
    );

    let image = http_get(server.local_addr, "/img/logo.svg");
    assert_eq!(image.status, 200);
    assert_eq!(image.header("content-type"), Some("image/svg+xml"));
    assert_eq!(image.header("cache-control"), Some("public, max-age=86400"));
    assert_eq!(image.header("x-efbx-cache-mode"), Some("static-image-24h"));

    server.shutdown();
}

#[test]
fn injects_disk_application_html_only_for_catalogue_apps() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    server.set_app_catalogue(&[AppCatalogueEntry {
        id: "42".to_owned(),
        folder_name: "eBrief".to_owned(),
    }]);

    let catalogue_app = http_get(server.local_addr, "/ebrief/index.html");
    assert_eq!(catalogue_app.status, 200);
    assert!(String::from_utf8_lossy(&catalogue_app.body).contains("const token = \"ebrief."));
    assert_eq!(
        catalogue_app.header("content-type"),
        Some("text/html; charset=utf-8")
    );

    let unknown_app = http_get(server.local_addr, "/mystery/index.html");
    assert_eq!(unknown_app.status, 200);
    assert!(!String::from_utf8_lossy(&unknown_app.body).contains("data-efbx-api-bootstrap"));
    assert_eq!(unknown_app.header("content-type"), Some("text/html"));
    assert_eq!(
        unknown_app.header("x-efbx-cache-mode"),
        Some("index-revalidate")
    );

    server.clear_app_catalogue();
    let removed_app = http_get(server.local_addr, "/ebrief/index.html");
    assert_eq!(removed_app.status, 200);
    assert!(!String::from_utf8_lossy(&removed_app.body).contains("data-efbx-api-bootstrap"));

    server.shutdown();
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

    let authorized = http_request(
        server.local_addr,
        "GET",
        "/efbx/charts",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(authorized.status, 404);

    let public_simbrief = http_get(server.local_addr, "/efbx/simbrief/json");
    assert_eq!(public_simbrief.status, 404);

    let loopback_development = http_get(server.local_addr, "/efbx/charts?dev=1");
    assert_eq!(loopback_development.status, 404);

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

    let resource = http_request(
        server.local_addr,
        "GET",
        "/efbx/tiles/example.png",
        &[
            ("Cookie", &format!("EFBX-Resources={resources}")),
            ("Referer", &format!("http://{}/", server.local_addr)),
        ],
    );
    assert_eq!(resource.status, 404);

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
