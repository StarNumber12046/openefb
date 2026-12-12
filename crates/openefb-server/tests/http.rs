use std::fs;
use std::io::{Cursor, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use openefb_server::{spawn_server, ServerConfig};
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
        fs::write(root.join("index.html"), "<html>shell</html>").expect("write index.html");
        fs::write(root.join("index_login.html"), "<html>login</html>")
            .expect("write index_login.html");
        fs::write(root.join("site.css"), "body { color: white; }").expect("write site.css");
        fs::write(root.join("asset.txt"), "0123456789").expect("write asset.txt");
        fs::write(root.join("img").join("logo.svg"), "<svg/>").expect("write logo.svg");
        fs::write(root.join("js").join("common.js"), "disk-common-js")
            .expect("write the disk application file");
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

    let index = http_get(server.local_addr, "/");
    assert_eq!(index.status, 200);
    assert_eq!(index.body, b"<html>shell</html>");
    assert_eq!(
        index.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        index.header("cache-control"),
        Some("no-cache, must-revalidate")
    );
    assert_eq!(index.header("x-efbx-cache-mode"), Some("index-revalidate"));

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
fn encrypted_application_archives_override_disk_files_after_authentication() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    let before_authentication = http_get(server.local_addr, "/js/common.js");
    assert_eq!(before_authentication.status, 200);
    assert_eq!(before_authentication.body, b"disk-common-js");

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
