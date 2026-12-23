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
    spawn_server, AppCatalogueEntry, AuthenticatedSession, Location, PayloadStation, ServerConfig,
    SimState,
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

/// The key of the picker of the files that the frontend of the shell carries.
///
/// The original writes the key of the picker into the script that it adds to
/// every page of the window of efbX, so the test reads it from the page.
fn picker_key(response: &HttpResponse) -> String {
    let body = String::from_utf8_lossy(&response.body);
    let marker = "'X-EFBX-Picker-Key': '";
    let start = body.find(marker).expect("the key of the picker") + marker.len();
    let end = body[start..]
        .find('\'')
        .expect("the end of the key of the picker")
        + start;
    body[start..end].to_owned()
}

/// Writes a request that names another authority of the host.
///
/// The picker of the files only answers the request of the window of efbX,
/// which reaches the connector under the fixed address of the connector, so
/// the test names that address in the header of the host.
fn http_post_to_authority(
    address: SocketAddr,
    authority: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> HttpResponse {
    let mut stream = TcpStream::connect(address).expect("connect to OpenEFB server");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    let mut request = Vec::new();
    write!(request, "POST {path} HTTP/1.1\r\nHost: {authority}\r\n").expect("write request");
    write!(request, "Connection: close\r\n").expect("write request headers");
    for (name, value) in headers {
        write!(request, "{name}: {value}\r\n").expect("write request header");
    }
    write!(request, "Content-Length: {}\r\n\r\n", body.len()).expect("write content length");
    request.extend_from_slice(body);
    stream.write_all(&request).expect("write request");

    parse_response(read_http_response(&mut stream))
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
    // The original writes the address of the connector into the script of the
    // picker as a JSON text, so the script of the frontend stays valid.
    assert!(index_body.contains("<script data-efbx-upload-picker>"));
    assert!(index_body.contains("if (location.origin !== \"http://localhost:35810\") return;"));
    assert!(!index_body.contains("__EFBX_LOCAL_ORIGIN__"));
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
    server.set_app_catalogue(&[AppCatalogueEntry::new("42", "eBrief")]);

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
fn serves_the_client_safe_settings_document() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"accessCode":"stored","refreshToken":"hidden","loggedInUserID":"12345"},"nested":{"temp_refreshToken":"hidden"}}"#,
    )
    .expect("write the settings file");
    fs::write(
        app_data.join("PrivacyConsent.json"),
        br#"{"aggregateUsage":true,"crashDiagnostics":false}"#,
    )
    .expect("write the privacy consent file");
    server.set_app_data_root(Some(app_data.clone()));
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let settings = http_request(
        server.local_addr,
        "GET",
        "/efbx/settings/get",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(settings.status, 200);
    assert_eq!(settings.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&settings.body).expect("valid settings JSON");
    assert_eq!(
        body["root"]["accessCode"],
        serde_json::Value::String("stored".into())
    );
    assert!(body["root"].get("refreshToken").is_none());
    assert!(body["nested"].get("temp_refreshToken").is_none());
    assert_eq!(
        body["privacyConsent"]["analytics"],
        serde_json::Value::Bool(true)
    );
    assert_eq!(
        body["root"]["simbrief_refresh_token_available"],
        serde_json::Value::Bool(false)
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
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

#[test]
fn serves_the_private_application_store() {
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

    let missing_marker = http_post(
        server.local_addr,
        "/efbx/private-store",
        &[("X-EFBX-Access", &token), ("Origin", &origin)],
        br#"{"appFolder":"eBrief","userId":"12345","action":"get","key":"seat"}"#,
    );
    assert_eq!(missing_marker.status, 403);
    assert_eq!(
        missing_marker.body,
        br#"{"ok":false,"error":"same_origin_required"}"#
    );
    assert_eq!(missing_marker.header("cache-control"), Some("no-store"));
    assert_eq!(
        missing_marker.header("x-content-type-options"),
        Some("nosniff")
    );
    assert_eq!(missing_marker.header("access-control-allow-origin"), None);

    let stored = http_post(
        server.local_addr,
        "/efbx/private-store",
        &[
            ("X-EFBX-Access", &token),
            ("X-EfbX-Private-Store", "1"),
            ("Origin", &origin),
            ("Content-Type", "application/json"),
        ],
        br#"{"appFolder":"eBrief","userId":"12345","action":"set","key":"seat","value":"12A"}"#,
    );
    assert_eq!(stored.status, 200);
    assert_eq!(stored.body, br#"{"ok":true,"removed":false}"#);

    let fetched = http_post(
        server.local_addr,
        "/efbx/private-store",
        &[
            ("X-EFBX-Access", &token),
            ("X-EfbX-Private-Store", "1"),
            ("Origin", &origin),
            ("Content-Type", "application/json"),
        ],
        br#"{"appFolder":"eBrief","userId":"12345","action":"get","key":"seat"}"#,
    );
    assert_eq!(fetched.status, 200);
    assert_eq!(fetched.body, br#"{"ok":true,"found":true,"value":"12A"}"#);

    let wrong_user = http_post(
        server.local_addr,
        "/efbx/private-store",
        &[
            ("X-EFBX-Access", &token),
            ("X-EfbX-Private-Store", "1"),
            ("Origin", &origin),
            ("Content-Type", "application/json"),
        ],
        br#"{"appFolder":"eBrief","userId":"99999","action":"get","key":"seat"}"#,
    );
    assert_eq!(wrong_user.status, 409);
    assert_eq!(
        wrong_user.body,
        br#"{"ok":false,"error":"user_changed_reinitialise_app"}"#
    );

    let unknown_app = http_post(
        server.local_addr,
        "/efbx/private-store",
        &[
            ("X-EFBX-Access", &token),
            ("X-EfbX-Private-Store", "1"),
            ("Origin", &origin),
            ("Content-Type", "application/json"),
        ],
        br#"{"appFolder":"mystery","userId":"12345","action":"get","key":"seat"}"#,
    );
    assert_eq!(unknown_app.status, 404);
    assert_eq!(
        unknown_app.body,
        br#"{"ok":false,"error":"app_not_installed"}"#
    );

    let user_hash = sha256_hex_uppercase(b"12345");
    let app_hash = sha256_hex_uppercase(b"42");
    let store = app_data
        .join("PrivateAppData")
        .join(&user_hash)
        .join(format!("{app_hash}.json"));
    assert!(store.is_file(), "the private store file was not written");

    let _ = fs::remove_dir_all(&app_data);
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
fn reports_an_unknown_post_endpoint_like_the_original() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original sends every POST request through a dedicated switch. A
    // path that the switch does not know is never served from the frontend
    // tree.
    let unknown = http_post(server.local_addr, "/site.css", &[], b"");
    assert_eq!(unknown.status, 404);
    assert_eq!(
        unknown.body,
        br#"{"success":false,"error":"unknown_post_endpoint","path":"/site.css"}"#
    );

    // An unregistered API path never reaches the switch: the access policy
    // denies it first, exactly like the original connector.
    let unknown_api = http_post(
        server.local_addr,
        "/efbx/not-a-route",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(unknown_api.status, 403);
    assert_eq!(
        unknown_api.header("x-efbx-access-error"),
        Some("page_not_allowed")
    );

    // Every registered route of the original is ported, so the request of the
    // picker of the files now reaches the handler of the port, which refuses
    // the request that does not come from the window of efbX.
    let unported = http_post(
        server.local_addr,
        "/efbx/desktop/upload-picker",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(unported.status, 403);
    assert!(unported.body.is_empty());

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
fn reports_the_removed_navigation_search_like_the_original() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let search = http_request(
        server.local_addr,
        "GET",
        "/efbx/navigation/search",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(search.status, 200);
    assert_eq!(
        search.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(
        String::from_utf8_lossy(&search.body),
        r#"{"ready":false,"loading":false,"available":false,"error":"Waypoint and navaid search is unavailable until a replacement navigation source is installed.","results":[]}"#
    );

    server.shutdown();
}

#[test]
fn serves_the_index_document_of_an_encrypted_application_folder() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server
        .set_archive_key_base64(&test_archive_key_base64())
        .expect("install the test archive key");
    server.bind_account("12345").expect("bind the test account");

    // The original resolves a request for an application folder to the
    // `index.html` entry of its encrypted archive.
    let folder = http_get(server.local_addr, "/js");
    assert_eq!(folder.status, 200);
    assert_eq!(
        folder.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert!(String::from_utf8_lossy(&folder.body).contains("<title>archive</title>"));

    // The shell index itself always comes from disk.
    let index = http_get(server.local_addr, "/index.html");
    assert_eq!(index.status, 200);
    assert!(String::from_utf8_lossy(&index.body).contains("shell"));
    assert!(!String::from_utf8_lossy(&index.body).contains("<title>archive</title>"));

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

/// The simulator state that the adapter of a running simulator publishes.
fn running_sim_state() -> SimState {
    SimState {
        connected: true,
        running: true,
        updated_at: Some(SystemTime::now()),
        title: Some("A320".to_owned()),
        aircraft_folder: Some("Airbus A320".to_owned()),
        indicated_altitude_feet: 12_345.0,
        location: Location {
            latitude: 51.4,
            longitude: -0.19,
            gross_weight: 120_000.0,
            fuel_on_board: 20_000.0,
            empty_weight: 90_000.0,
            max_gross_weight: 150_000.0,
            centre_of_gravity_percent: 0.25,
            payload_station_count: 2.0,
            payload_stations: vec![PayloadStation {
                index: 1,
                name: "FWD HOLD".to_owned(),
                weight_pounds: 1_000.0,
            }],
            engines_running: vec![true, false],
            ..Location::default()
        },
        ..SimState::default()
    }
}

#[test]
fn serves_the_simulator_telemetry_like_the_original() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original starts with the title `None`, no connection and a
    // simulator that is not running. It refuses the telemetry with the
    // status of a stale simulator.
    let refused = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(refused.status, 503);
    assert_eq!(
        refused.body,
        br#"{"error":"simulator not running or data stale"}"#
    );
    assert_eq!(
        refused.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(refused.header("pragma"), Some("no-cache"));
    assert_eq!(refused.header("content-type"), Some("application/json"));
    // The original removes the permissive origin for its API routes.
    assert_eq!(refused.header("access-control-allow-origin"), None);
    assert_eq!(
        refused.header("access-control-allow-methods"),
        Some("GET, POST, PUT, DELETE, OPTIONS")
    );

    // A fresh snapshot of a running simulator is served in full.
    server.publish_sim_state(running_sim_state());
    let served = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(served.status, 200);
    assert_eq!(
        served.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(served.header("pragma"), Some("no-cache"));
    let body: serde_json::Value =
        serde_json::from_slice(&served.body).expect("valid telemetry JSON");
    assert_eq!(body["Title"], serde_json::Value::String("A320".to_owned()));
    assert_eq!(
        body["AircraftFolder"],
        serde_json::Value::String("Airbus A320".to_owned())
    );
    assert_eq!(body["Latitude"], serde_json::json!(51.4));
    assert_eq!(body["Longitude"], serde_json::json!(-0.19));
    assert_eq!(body["IndicatedAltitude"], serde_json::json!(12345.0));
    assert_eq!(body["EnginesRunning"], serde_json::json!([true, false]));
    assert_eq!(body["SimRate"], serde_json::json!(1.0));
    assert_eq!(body["SimRateActive"], serde_json::json!(false));
    assert_eq!(
        body["WeightBalance"]["GrossWeightLb"],
        serde_json::json!(120000.0)
    );
    assert_eq!(
        body["WeightBalance"]["GrossWeightKg"],
        serde_json::json!(54431.1)
    );
    assert_eq!(
        body["WeightBalance"]["ZeroFuelWeightLb"],
        serde_json::json!(100000.0)
    );
    assert_eq!(body["WeightBalance"]["CgPercent"], serde_json::json!(25.0));
    assert_eq!(
        body["WeightBalance"]["PayloadStationCount"],
        serde_json::json!(2.0)
    );
    assert_eq!(
        body["WeightBalance"]["PayloadStations"][0]["Name"],
        serde_json::Value::String("FWD HOLD".to_owned())
    );

    // The original refuses a snapshot that is older than two seconds.
    let mut stale = running_sim_state();
    stale.updated_at = Some(SystemTime::now() - Duration::from_secs(3));
    server.publish_sim_state(stale);
    let refused = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(refused.status, 503);
    assert_eq!(
        refused.body,
        br#"{"error":"simulator not running or data stale"}"#
    );

    // A simulator that has not reported an aircraft at all is reported as
    // missing instead of stale.
    server.publish_sim_state(SimState {
        title: None,
        ..SimState::default()
    });
    let missing = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(missing.status, 404);
    assert_eq!(missing.body, br#"{"error":"no data yet"}"#);
    assert_eq!(
        missing.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );

    // The original dispatches the route without regard to the case of the
    // path.
    let mixed_case = http_request(
        server.local_addr,
        "GET",
        "/efbx/SimData",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(mixed_case.status, 404);
    assert_eq!(mixed_case.body, br#"{"error":"no data yet"}"#);

    server.shutdown();
}

#[test]
fn serves_the_simconnect_health_and_reconnect_routes_like_the_original() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The health route lives in the shared switch of the original, so every
    // method except `POST` reaches it.
    let health = http_request(
        server.local_addr,
        "GET",
        "/efbx/simconnect/health",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(health.status, 200);
    assert_eq!(health.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&health.body).expect("valid health JSON");
    assert_eq!(body["session"], serde_json::json!(0));
    assert_eq!(body["connected"], serde_json::json!(false));
    assert_eq!(body["running"], serde_json::json!(false));
    assert_eq!(body["locationConnected"], serde_json::json!(false));
    assert_eq!(
        body["aircraftTitle"],
        serde_json::Value::String("None".to_owned())
    );
    assert_eq!(body["pollCount"], serde_json::json!(0));
    assert!(body["lastAircraftCallbackUtc"].is_null());
    assert_eq!(body["recovery"]["pending"], serde_json::json!(false));
    assert_eq!(
        body["recovery"]["reason"],
        serde_json::Value::String("".to_owned())
    );

    // The access policy of the original registers the route for `GET` only,
    // so another method is denied before it reaches the handler.
    let put = http_request(
        server.local_addr,
        "PUT",
        "/efbx/SimConnect/Health",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(put.status, 403);
    assert_eq!(put.header("x-efbx-access-error"), Some("page_not_allowed"));

    // The reconnect is a diagnostic action, so the original only accepts it
    // with the diagnostic header.
    let denied = http_post(
        server.local_addr,
        "/efbx/simconnect/reconnect",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(denied.status, 403);
    assert_eq!(denied.header("content-type"), Some("application/json"));
    assert_eq!(
        denied.body,
        br#"{"error":"local_diagnostic_request_required"}"#
    );

    // With the diagnostic header the request is accepted, but there is no
    // simulator on the test machine, so the connector refuses it.
    let refused = http_post(
        server.local_addr,
        "/efbx/simconnect/reconnect",
        &[
            ("X-EFBX-Access", &token),
            ("X-EFBX-Diagnostic-Reconnect", "1"),
        ],
        b"",
    );
    assert_eq!(refused.status, 409);
    assert_eq!(refused.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&refused.body).expect("valid reconnect JSON");
    assert_eq!(body["accepted"], serde_json::json!(false));
    assert_eq!(
        body["reason"],
        serde_json::Value::String("simulator_process_not_running".to_owned())
    );
    assert!(body["health"]["session"].is_number());

    server.shutdown();
}

#[test]
fn serves_the_simulator_status_like_the_original() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original always answers the status route, even when no simulator
    // is running.
    let status = http_request(
        server.local_addr,
        "GET",
        "/simdata/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(status.status, 200);
    assert_eq!(status.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&status.body).expect("valid status JSON");
    for key in [
        "userGroup",
        "isPremium",
        "isFounder",
        "gsxRemoteRunning",
        "gsxRemoteAvailable",
        "gsxRemoteV2Connected",
        "gsxRemoteV2Running",
        "gsxRemoteV2Available",
        "gsxRemoteV2Port",
        "couatlRunning",
        "couatlAddonsiniExists",
        "UiVerbosityIs2",
        "couatlRemoteServerPort",
        "couatlRemoteServerPortFound",
        "flightSimulator2024Running",
        "flightSimulator2020Running",
        "anyFlightSimulatorRunning",
        "flightSimulatorWindow",
        "flightSimulatorWindowMinimized",
        "simConnected",
        "loadedIn",
        "couatlStarted",
        "menuOpen",
    ] {
        assert!(body.get(key).is_some(), "the status reports {key}");
    }
    assert_eq!(body["userGroup"], serde_json::json!(-1));
    assert_eq!(body["isPremium"], serde_json::json!(false));
    assert_eq!(body["isFounder"], serde_json::json!(false));
    assert_eq!(body["simConnected"], serde_json::json!(false));
    assert_eq!(body["loadedIn"], serde_json::json!(false));
    assert_eq!(
        body["flightSimulatorWindow"]["Found"],
        serde_json::json!(false)
    );

    // The account facts of the original reach the status document.
    let mut session = test_session();
    session.premium = true;
    session.founder = true;
    server
        .apply_session(&session, &[])
        .expect("apply the test session");
    server.set_user_group(2);

    // A connected simulator that reports a position is loaded in.
    server.publish_sim_state(running_sim_state());

    let status = http_request(
        server.local_addr,
        "GET",
        "/simdata/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(status.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&status.body).expect("valid status JSON");
    assert_eq!(body["userGroup"], serde_json::json!(2));
    assert_eq!(body["isPremium"], serde_json::json!(true));
    assert_eq!(body["isFounder"], serde_json::json!(true));
    assert_eq!(body["simConnected"], serde_json::json!(true));
    assert_eq!(body["loadedIn"], serde_json::json!(true));

    // The origin of the world is not a loaded-in position.
    let mut state = running_sim_state();
    state.location.latitude = 0.0;
    state.location.longitude = 0.0;
    server.publish_sim_state(state);
    let status = http_request(
        server.local_addr,
        "GET",
        "/simdata/status",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value = serde_json::from_slice(&status.body).expect("valid status JSON");
    assert_eq!(body["loadedIn"], serde_json::json!(false));

    server.shutdown();
}

#[test]
fn serves_the_installed_aircraft_routes_like_the_original() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    // The scan reads the simulator directories of the settings, so the test
    // uses a settings file of its own.
    let settings = test_app_data().join("Settings.json");
    server.set_installed_aircraft_settings_path(settings.clone());

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The route needs the access of the connector, so an anonymous request
    // is denied by the access policy of the original.
    let anonymous = http_get(server.local_addr, "/aircraft/installed");
    assert_eq!(anonymous.status, 403);
    assert_eq!(
        anonymous.header("x-efbx-access-error"),
        Some("missing_token")
    );

    // Before the first scan the original reports that nothing was scanned.
    let scanned = http_request(
        server.local_addr,
        "GET",
        "/aircraft/installed",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(scanned.status, 200);
    assert_eq!(scanned.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&scanned.body).expect("valid aircraft JSON");
    assert_eq!(body["Success"], serde_json::json!(false));
    assert_eq!(body["ScanSkipped"], serde_json::json!(true));
    assert_eq!(
        body["Reason"],
        serde_json::Value::String("not_scanned_yet".to_owned())
    );
    assert!(body["ScannedAtUtc"].is_null());
    assert_eq!(body["Count"], serde_json::json!(0));
    assert!(body["Items"].as_array().expect("the items").is_empty());

    // The original only accepts the two simulators of Microsoft Flight
    // Simulator.
    let invalid = http_request(
        server.local_addr,
        "GET",
        "/aircraft/installed?sim=2021",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(invalid.status, 400);
    assert_eq!(invalid.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&invalid.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::Value::String("invalid_sim".to_owned())
    );
    assert_eq!(
        body["details"],
        serde_json::Value::String(
            "Use sim=2020 or sim=2024, or omit sim to return all installed aircraft.".to_owned()
        )
    );

    // The rescan refreshes the cache before it answers.
    let rescan = http_request(
        server.local_addr,
        "GET",
        "/aircraft/installed/rescan",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(rescan.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&rescan.body).expect("valid aircraft JSON");
    assert!(body["ScannedAtUtc"].is_string());
    let reason = body["Reason"].as_str().expect("the reason of the scan");
    assert!(
        matches!(
            reason,
            "ok" | "package_folders_not_found" | "scan_partial_failure" | "scan_exception"
        ),
        "the scan reported {reason}"
    );

    // The simulator of the aircraft can be selected.
    let selected = http_request(
        server.local_addr,
        "GET",
        "/aircraft/installed?sim=2020",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(selected.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&selected.body).expect("valid aircraft JSON");
    assert_eq!(body["Count"], serde_json::json!(0));

    // The original dispatches the route without regard to the case of the
    // path.
    let mixed_case = http_request(
        server.local_addr,
        "GET",
        "/Aircraft/Installed",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(mixed_case.status, 200);

    server.shutdown();
}

#[test]
fn reports_the_installed_aircraft_of_a_package_folder() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");

    // The settings of the connector name the package folder of the
    // simulator.
    let root = test_app_data();
    let packages = root.join("packages");
    let package = packages.join("Community").join("pmdg-aircraft");
    let airplane = package.join("SimObjects").join("Airplanes").join("pmdg737");
    fs::create_dir_all(&airplane).expect("the aircraft folder");
    fs::write(
        package.join("manifest.json"),
        br#"{"content_type":"AIRCRAFT","title":"PMDG 737","creator":"PMDG"}"#,
    )
    .expect("the manifest");
    fs::write(
        airplane.join("aircraft.cfg"),
        "[fltsim.0]\ntitle = \"PMDG 737\"\nui_type = \"PMDG 737\"\n",
    )
    .expect("the aircraft configuration");
    fs::write(airplane.join("panel.cfg"), "").expect("the panel configuration");
    fs::write(
        root.join("Settings.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "root": { "loggedInUserID": "12345" },
            "12345": {
                "index": {
                    "msfsDirectories": {
                        "sims": {
                            "MSFS2024": {
                                "installedPackagesPaths": [packages.to_string_lossy()]
                            }
                        }
                    }
                }
            }
        }))
        .expect("the settings"),
    )
    .expect("the settings file");
    server.set_installed_aircraft_settings_path(root.join("Settings.json"));

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let rescan = http_request(
        server.local_addr,
        "GET",
        "/aircraft/installed/rescan",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(rescan.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&rescan.body).expect("valid aircraft JSON");
    assert_eq!(body["Success"], serde_json::json!(true));
    assert_eq!(body["ScanSkipped"], serde_json::json!(false));
    assert_eq!(body["Reason"], serde_json::Value::String("ok".to_owned()));
    assert_eq!(body["Count"], serde_json::json!(1));
    let item = &body["Items"][0];
    assert_eq!(
        item["FolderName"],
        serde_json::Value::String("pmdg-aircraft".to_owned())
    );
    assert_eq!(
        item["AircraftFolder"],
        serde_json::Value::String("pmdg737".to_owned())
    );
    assert_eq!(
        item["Title"],
        serde_json::Value::String("PMDG 737".to_owned())
    );
    assert_eq!(
        item["Creator"],
        serde_json::Value::String("PMDG".to_owned())
    );
    assert_eq!(
        item["SourceType"],
        serde_json::Value::String("Community".to_owned())
    );
    assert_eq!(item["SourceSim"], serde_json::json!(["MSFS2024"]));
    assert_eq!(
        item["Variants"][0]["Title"],
        serde_json::Value::String("PMDG 737".to_owned())
    );

    // The simulator of the aircraft can be selected.
    let selected = http_request(
        server.local_addr,
        "GET",
        "/aircraft/installed?sim=2024",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value =
        serde_json::from_slice(&selected.body).expect("valid aircraft JSON");
    assert_eq!(body["Count"], serde_json::json!(1));

    let other = http_request(
        server.local_addr,
        "GET",
        "/aircraft/installed?sim=2020",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value = serde_json::from_slice(&other.body).expect("valid aircraft JSON");
    assert_eq!(body["Count"], serde_json::json!(0));

    server.shutdown();
}

/// A tiny HTTP/1.1 mock of the efbX backend.
///
/// The mock answers one request per connection and records the requests it
/// received, so the test can assert on them after the route answered.
struct MockBackend {
    address: SocketAddr,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}

impl MockBackend {
    fn start(responses: Vec<(String, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock backend");
        let address = listener.local_addr().expect("mock backend address");
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));

        let recorded = Arc::clone(&requests);
        std::thread::spawn(move || {
            for (_expected_path, body) in responses {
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
                if let Ok(mut recorded) = recorded.lock() {
                    recorded.push(String::from_utf8_lossy(&request).into_owned());
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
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

/// The session service of a test that points at a mock backend.
fn mock_session_service(address: SocketAddr) -> openefb_server::AccountSessionService {
    openefb_server::AccountSessionService::new(openefb_server::AccountSessionConfig {
        settings_path: test_app_data().join("Settings.json"),
        device_identity_path: test_app_data().join("DeviceIdentity.json"),
        validate_url: format!("http://{address}/auth/validate.php"),
        refresh_url: format!("http://{address}/auth/refreshTokens.php"),
        app_stream_url: format!("http://{address}/version/checkVersion.php"),
        app_catalogue_url: format!("http://{address}/php/getUserApps.php"),
        time_zone: "UTC".to_owned(),
        device_identity: Some("a".repeat(64)),
    })
    .expect("the session service")
}

#[test]
fn publishes_the_verified_account_session() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // Without an account the original asks the frontend to sign in.
    let anonymous = http_request(
        server.local_addr,
        "GET",
        "/efbx/auth/session",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(anonymous.status, 401);
    assert_eq!(anonymous.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&anonymous.body).expect("valid session JSON");
    assert_eq!(body["status"], serde_json::json!("invalid"));
    assert_eq!(body["error"], serde_json::json!("sign_in_required"));

    // The route needs the access of the connector.
    let denied = http_get(server.local_addr, "/efbx/auth/session");
    assert_eq!(denied.status, 403);

    // A restored session is published with the facts of the account. The
    // original binds the account before the frontend loads, so the token of
    // the page belongs to the account.
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    let valid = http_request(
        server.local_addr,
        "GET",
        "/efbx/auth/session",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(valid.status, 200);
    assert_eq!(valid.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&valid.body).expect("valid session JSON");
    assert_eq!(body["status"], serde_json::json!("valid"));
    assert_eq!(body["userId"], serde_json::json!("12345"));
    assert_eq!(body["username"], serde_json::json!("tester"));
    assert_eq!(
        body["useremail"],
        serde_json::json!("tester@example.invalid")
    );
    assert_eq!(body["userFirst"], serde_json::json!("Test"));
    assert_eq!(body["userLast"], serde_json::json!("User"));

    server.shutdown();
}

#[test]
fn reports_an_unavailable_account_session() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    server.set_session_failure("authentication_unavailable");
    let unavailable = http_request(
        server.local_addr,
        "GET",
        "/efbx/auth/session",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(unavailable.status, 503);
    assert_eq!(unavailable.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&unavailable.body).expect("valid session JSON");
    assert_eq!(body["status"], serde_json::json!("invalid"));
    assert_eq!(
        body["error"],
        serde_json::json!("authentication_unavailable")
    );

    server.shutdown();
}

#[test]
fn publishes_the_airport_lookup() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original refuses the list until the dataset was loaded.
    for path in ["/efbx/airports", "/efbx/airports/"] {
        let not_ready = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
        assert_eq!(not_ready.status, 503, "the answer of {path}");
        assert_eq!(not_ready.header("content-type"), Some("application/json"));
        let body: serde_json::Value =
            serde_json::from_slice(&not_ready.body).expect("valid error JSON");
        assert_eq!(body["success"], serde_json::json!(false));
        assert_eq!(body["error"], serde_json::json!("airport_data_not_ready"));
    }

    server.set_airport_lookup(vec![openefb_server::AirportLookupItem {
        ident: "KJFK".to_owned(),
        iata_code: Some("JFK".to_owned()),
        name: Some("John F Kennedy International Airport".to_owned()),
        municipality: Some("New York".to_owned()),
        iso_country: Some("US".to_owned()),
        iso_region: Some("NY".to_owned()),
        airport_type: Some("large_airport".to_owned()),
        latitude_deg: 40.6398,
        longitude_deg: -73.7789,
    }]);

    for path in ["/efbx/airports", "/efbx/airports/"] {
        let ready = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
        assert_eq!(ready.status, 200, "the answer of {path}");
        assert_eq!(ready.header("content-type"), Some("application/json"));
        assert_eq!(ready.header("cache-control"), Some("private, max-age=3600"));
        let body: serde_json::Value =
            serde_json::from_slice(&ready.body).expect("valid airport JSON");
        let airport = &body[0];
        assert_eq!(airport["ident"], serde_json::json!("KJFK"));
        assert_eq!(airport["iata_code"], serde_json::json!("JFK"));
        assert_eq!(
            airport["name"],
            serde_json::json!("John F Kennedy International Airport")
        );
        assert_eq!(airport["municipality"], serde_json::json!("New York"));
        assert_eq!(airport["iso_country"], serde_json::json!("US"));
        assert_eq!(airport["iso_region"], serde_json::json!("NY"));
        assert_eq!(airport["type"], serde_json::json!("large_airport"));
        assert_eq!(airport["latitude_deg"], serde_json::json!(40.6398));
        assert_eq!(airport["longitude_deg"], serde_json::json!(-73.7789));
    }

    server.shutdown();
}

#[test]
fn publishes_the_catalogue_of_the_installed_applications() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    server.set_app_catalogue(&[
        openefb_server::AppCatalogueEntry {
            app_name: Some("eBrief".to_owned()),
            app_img: Some("img/logo/logo1_SML.png".to_owned()),
            app_hash: Some("abc123".to_owned()),
            app_description: Some("The briefing".to_owned()),
            auto_open: Some("0".to_owned()),
            ..openefb_server::AppCatalogueEntry::new("42", "eBrief")
        },
        openefb_server::AppCatalogueEntry::new("7", "routeManual"),
    ]);

    let catalogue = http_request(
        server.local_addr,
        "GET",
        "/efbx/settings/apps",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(catalogue.status, 200);
    assert_eq!(catalogue.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&catalogue.body).expect("valid catalogue JSON");
    assert_eq!(body["42"]["FolderName"], serde_json::json!("eBrief"));
    assert_eq!(body["42"]["AppName"], serde_json::json!("eBrief"));
    assert_eq!(
        body["42"]["AppImg"],
        serde_json::json!("img/logo/logo1_SML.png")
    );
    assert_eq!(body["42"]["AppHash"], serde_json::json!("abc123"));
    assert_eq!(
        body["42"]["AppDescription"],
        serde_json::json!("The briefing")
    );
    assert_eq!(body["42"]["AutoOpen"], serde_json::json!("0"));
    assert_eq!(body["7"]["FolderName"], serde_json::json!("routeManual"));
    assert!(body["7"]["AppName"].is_null());

    let identifiers = http_request(
        server.local_addr,
        "GET",
        "/efbx/settings/appids",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(identifiers.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&identifiers.body).expect("valid identifier JSON");
    assert_eq!(body, serde_json::json!(["42", "7"]));

    server.shutdown();
}

#[test]
fn refreshes_the_catalogue_when_the_frontend_asks_for_it() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let backend = MockBackend::start(vec![
        (
            "POST /version/checkVersion.php".to_owned(),
            serde_json::json!({
                "success": true,
                "deviceKnown": true,
                "userGroup": 1
            })
            .to_string(),
        ),
        (
            "GET /php/getUserApps.php".to_owned(),
            serde_json::json!({
                "apps": {
                    "42": {
                        "folderName": "eBrief",
                        "AppName": "eBrief",
                        "AppImg": "img/logo/logo1_SML.png",
                        "AppHash": "abc123",
                        "AppDescription": "The briefing",
                        "AutoOpen": "0"
                    }
                },
                "appOrder": ["42"]
            })
            .to_string(),
        ),
    ]);

    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    server.set_session_service(Arc::new(mock_session_service(backend.address)));

    // A body that names another account is refused.
    let mismatch = http_post(
        server.local_addr,
        "/efbx/settings/user",
        &[("X-EFBX-Access", &token)],
        b"99999",
    );
    assert_eq!(mismatch.status, 401);
    let body: serde_json::Value = serde_json::from_slice(&mismatch.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("session_user_mismatch"));

    // The original refreshes the catalogue of the account.
    let refreshed = http_post(
        server.local_addr,
        "/efbx/settings/user",
        &[("X-EFBX-Access", &token)],
        b"12345",
    );
    assert_eq!(refreshed.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&refreshed.body).expect("valid result JSON");
    assert_eq!(body["success"], serde_json::json!(true));

    let catalogue = http_request(
        server.local_addr,
        "GET",
        "/efbx/settings/apps",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value =
        serde_json::from_slice(&catalogue.body).expect("valid catalogue JSON");
    assert_eq!(body["42"]["FolderName"], serde_json::json!("eBrief"));
    assert_eq!(body["42"]["AppName"], serde_json::json!("eBrief"));
    assert_eq!(body["42"]["AppHash"], serde_json::json!("abc123"));

    let requests = backend.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.starts_with("GET /php/getUserApps.php")),
        "the catalogue was not loaded: {requests:?}"
    );

    server.shutdown();
}

#[test]
fn refuses_to_refresh_the_catalogue_without_an_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let refused = http_post(
        server.local_addr,
        "/efbx/settings/user",
        &[("X-EFBX-Access", &token)],
        b"12345",
    );
    assert_eq!(refused.status, 401);
    let body: serde_json::Value = serde_json::from_slice(&refused.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("sign_in_required"));

    server.shutdown();
}

#[test]
fn publishes_the_version_of_the_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let backend = MockBackend::start(vec![(
        "POST /version/checkVersion.php".to_owned(),
        serde_json::json!({
            "success": true,
            "deviceKnown": true,
            "userGroup": 1,
            "maxUserGroup": 2,
            "streamResolution": "authenticated",
            "latestVersion": "1.1.9",
            "upToDate": false
        })
        .to_string(),
    )]);

    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    server.set_session_service(Arc::new(mock_session_service(backend.address)));
    server.set_installed_version(Some("1.1.5"));
    server.set_loaded_shell_stream(Some("beta"));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/version",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid version JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["installedVersion"], serde_json::json!("1.1.5"));
    assert_eq!(body["loadedShellStream"], serde_json::json!("beta"));
    assert_eq!(body["selectedStream"], serde_json::json!("beta"));
    assert_eq!(body["maxEntitledStream"], serde_json::json!("alpha"));
    assert_eq!(body["streamSelectionVerified"], serde_json::json!(true));
    assert_eq!(body["streamMatchesSelection"], serde_json::json!(true));
    assert_eq!(body["streamMismatch"], serde_json::json!(false));

    // The original sends the installed version and the identity of the
    // device to the backend.
    let requests = backend.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("\"currentVersion\":\"1.1.5\"")
                && request.contains("\"macEnt\"")),
        "the version check did not name the installed version: {requests:?}"
    );

    // The original reports the group of the account in the simulator status.
    let status = http_request(
        server.local_addr,
        "GET",
        "/simdata/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(status.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&status.body).expect("valid status JSON");
    assert_eq!(body["userGroup"], serde_json::json!(1));

    server.shutdown();
}

#[test]
fn mirrors_the_failure_of_the_version_check() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let backend = MockBackend::start(vec![(
        "POST /version/checkVersion.php".to_owned(),
        "the backend is unhappy".to_owned(),
    )]);

    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    server.set_session_service(Arc::new(mock_session_service(backend.address)));
    server.set_installed_version(Some("1.1.5"));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/version",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    // The original publishes the answer of the backend unchanged when the
    // backend did not write a document that it could read.
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "the backend is unhappy"
    );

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
    },
    {
      "name": "iniBuilds A380",
      "fuel": { "route": "inibuilds_setfuel" },
      "payload": {
        "route": "inibuilds_a380_stations",
        "passengerStationIndices": [ 6, 7, 8, 9, 10, 11, 12 ],
        "cargoStationIndices": [ 3, 4, 5 ]
      },
      "aircraftFolderContains": [ "inibuilds", "a380" ]
    },
    {
      "name": "iFly 737 MAX 8",
      "fuel": { "route": "ifly_737max", "gsxRefuelRateKgPerMinute": 1200 },
      "payload": {
        "route": "ifly_737max_zfw",
        "passengerStationIndices": [ 1, 2, 3, 4, 5, 6, 7 ],
        "cargoStationIndices": [ 8, 9 ]
      },
      "aircraftFolderContains": [ "ifly" ]
    },
    {
      "name": "Fenix",
      "fuel": { "route": "fenix_graphql", "gsxRefuelRateKgPerMinute": 1200 },
      "payload": { "route": "fenix_graphql" },
      "aircraftFolderContains": [ "fenix" ]
    }
  ]
}"#;

/// A fake aircraft that records the writes of the routes.
struct FakeAircraft {
    title: String,
    tanks: Vec<openefb_server::aircraft_ops::FuelTankStatus>,
    stations: std::sync::Mutex<Vec<openefb_server::PayloadStation>>,
    tracks_payload_stations: bool,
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
            stations: std::sync::Mutex::new(vec![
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
            ]),
            tracks_payload_stations: false,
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

    /// Publishes the parkings of the airport of the aircraft.
    fn set_native_parkings(&self, parkings: Vec<openefb_server::NativeParking>) {
        if let Ok(mut published) = self.native_parkings.lock() {
            *published = parkings;
        }
    }

    /// Publishes the jetways of the airport of the aircraft.
    fn set_native_jetways(&self, jetways: Vec<openefb_server::NativeJetway>) {
        if let Ok(mut published) = self.native_jetways.lock() {
            *published = jetways;
        }
    }

    /// The number of times that the routes moved the jetway.
    fn jetway_toggles(&self) -> usize {
        self.jetway_toggles
            .lock()
            .map(|toggles| *toggles)
            .unwrap_or_default()
    }

    /// The doors that the routes wrote.
    fn doors(&self) -> Vec<(String, String, bool)> {
        self.written_doors
            .lock()
            .map(|doors| doors.clone())
            .unwrap_or_default()
    }

    /// The local variables that the routes wrote.
    fn variables(&self) -> Vec<(String, f64)> {
        self.written_variables
            .lock()
            .map(|variables| variables.clone())
            .unwrap_or_default()
    }

    /// The events that the routes sent.
    fn events(&self) -> Vec<(u32, String, u32, u32)> {
        self.written_events
            .lock()
            .map(|events| events.clone())
            .unwrap_or_default()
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

    /// Gives the fake aircraft the unit of the weight of a PMDG aircraft.
    ///
    /// The original reads the unit of the weight of the aircraft out of the
    /// data of its electronic flight bag. The fake aircraft answers with the
    /// unit of the test, or with nothing when the aircraft does not report
    /// its data.
    fn with_pmdg_weight_unit(self, unit: Option<bool>) -> Self {
        let mut current = self
            .pmdg_weight_unit
            .lock()
            .expect("lock the data of the aircraft");
        *current = unit;
        drop(current);
        self
    }

    /// Gives the fake aircraft the zero fuel weight that it reports.
    ///
    /// The original reads the weight balance of the aircraft, so the fake
    /// aircraft reports the amount that the test gave it.
    fn with_zfw_kg(self, zfw_kg: f64) -> Self {
        let mut current = self.zfw_kg.lock().expect("lock the weight of the aircraft");
        *current = Some(zfw_kg);
        drop(current);
        self
    }

    /// Gives the fake aircraft the stations of an aircraft.
    ///
    /// The original reads the stations of the aircraft out of the simulator.
    /// The fake aircraft keeps the weight that the adapter wrote into them,
    /// so that it reports the load that it carries.
    fn with_payload_stations(mut self, stations: Vec<openefb_server::PayloadStation>) -> Self {
        let mut current = self
            .stations
            .lock()
            .expect("lock the stations of the aircraft");
        *current = stations;
        drop(current);
        self.tracks_payload_stations = true;
        self
    }

    /// The keys of the CDU that the routes pressed.
    fn cdu_keys(&self) -> Vec<(String, u32)> {
        self.pmdg_keys
            .lock()
            .map(|keys| keys.clone())
            .unwrap_or_default()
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

/// The tanks of the TFDi MD-11.
///
/// The original reads the capacity of the tanks of the aircraft from the
/// simulator.
fn tfdi_md11_tanks() -> Vec<openefb_server::aircraft_ops::FuelTankStatus> {
    [
        ("LEFT", 25_000.0),
        ("RIGHT", 25_000.0),
        ("CENTER", 10_000.0),
        ("CENTER2", 5_000.0),
        ("CENTER3", 5_000.0),
        ("EXTERNAL1", 3_000.0),
        ("LEFTAUX", 2_000.0),
        ("RIGHTAUX", 2_000.0),
    ]
    .into_iter()
    .map(
        |(name, capacity_kg)| openefb_server::aircraft_ops::FuelTankStatus {
            name,
            capacity_kg,
            level_kg: 0.0,
        },
    )
    .collect()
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
            .lock()
            .map(|stations| {
                stations
                    .iter()
                    .map(|station| openefb_server::aircraft_ops::PayloadStationInfo {
                        index: station.index,
                        name: station.name.clone(),
                        weight_kg: station.weight_pounds * 0.453_592_37,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn empty_weight_kg(&self) -> f64 {
        40_000.0
    }

    fn payload_kg(&self) -> f64 {
        if self.tracks_payload_stations {
            // The original reads the weight balance of the aircraft, so the
            // fake aircraft reports the load that its stations carry.
            return self
                .stations
                .lock()
                .map(|stations| {
                    stations
                        .iter()
                        .map(|station| station.weight_pounds * 0.453_592_37)
                        .sum()
                })
                .unwrap_or_default();
        }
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
            if self.tracks_payload_stations {
                if let Ok(mut stations) = self.stations.lock() {
                    if let Some(station) =
                        stations.iter_mut().find(|station| station.index == index)
                    {
                        station.weight_pounds = weight_kg / 0.453_592_37;
                    }
                }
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

/// Starts a server that believes that an aircraft of the adapters of the
/// payload is loaded and returns the fake aircraft with it.
///
/// The original chooses the adapter of the payload with the route that the
/// profile of the loaded aircraft names.
fn start_with_payload_aircraft(
    frontend: &TestFrontend,
    folder: &str,
    aircraft: FakeAircraft,
) -> (openefb_server::ServerHandle, Arc<FakeAircraft>) {
    let server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    server.set_aircraft_profiles(Some(Arc::new(
        openefb_server::AircraftProfileCatalogue::parse(TEST_AIRCRAFT_PROFILES)
            .expect("the test aircraft profiles"),
    )));
    let aircraft = Arc::new(aircraft);
    server.set_aircraft_ops(Arc::clone(&aircraft) as Arc<dyn openefb_server::AircraftOps>);

    let mut state = SimState {
        connected: true,
        running: true,
        title: Some("Test Aircraft".to_owned()),
        aircraft_folder: Some(folder.to_owned()),
        ..SimState::default()
    };
    state.location.on_ground = true;
    state.location.engines_running = vec![false, false];
    state.updated_at = Some(SystemTime::now());
    server.publish_sim_state(state);
    (server, aircraft)
}

#[test]
fn refuses_a_fuel_order_for_an_unsupported_aircraft() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1000}"#,
    );
    assert_eq!(response.status, 500);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("fuel_orchestrator_failed"));
    assert_eq!(
        body["detail"],
        serde_json::json!(
            "This aircraft is not supported by eBrief, or its aircraft folder has not been identified yet."
        )
    );

    server.shutdown();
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
fn fills_the_tanks_of_the_aircraft() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 4000, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["strategy"], serde_json::json!("genericMsfsTanks"));
    assert_eq!(body["method"], serde_json::json!("instant"));
    assert_eq!(body["methodNumber"], serde_json::json!(1));
    assert_eq!(body["mode"], serde_json::json!("instant"));
    assert_eq!(body["durationSeconds"], serde_json::json!(0));
    assert_eq!(body["currentFuelKg"], serde_json::json!(2000.0));
    assert_eq!(body["requestedTotalKg"], serde_json::json!(4000.0));
    assert_eq!(body["targetFuelKg"], serde_json::json!(4000.0));

    server.shutdown();
}

#[test]
fn reports_the_tanks_of_the_aircraft_like_the_original() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/getfuel",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");

    // The original answers with the dictionary of the eleven tanks of the
    // enumeration `Data.FuelTank`, with the capacity and the level in
    // kilograms.
    for name in [
        "LEFT",
        "RIGHT",
        "LEFTAUX",
        "RIGHTAUX",
        "CENTER",
        "CENTER2",
        "CENTER3",
        "EXTERNAL1",
        "EXTERNAL2",
        "RIGHTTIP",
        "LEFTTIP",
    ] {
        assert!(body.get(name).is_some(), "the tank {name} is missing");
        assert!(body[name].get("Capacity").is_some());
        assert!(body[name].get("Level").is_some());
    }
    assert_eq!(body["LEFT"]["Capacity"], serde_json::json!(5000.0));
    assert_eq!(body["LEFT"]["Level"], serde_json::json!(1000.0));
    assert_eq!(body["RIGHT"]["Capacity"], serde_json::json!(5000.0));
    assert_eq!(body["RIGHT"]["Level"], serde_json::json!(1000.0));
    // The aircraft of the test has no other tank.
    assert_eq!(body["CENTER"]["Capacity"], serde_json::json!(0.0));
    assert_eq!(body["CENTER"]["Level"], serde_json::json!(0.0));

    server.shutdown();
}

#[test]
fn fills_the_tanks_of_the_aircraft_with_the_legacy_fuel_route() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original reads the levels of the tanks of the aircraft.
    let response = http_post(
        server.local_addr,
        "/efbx/simdata/setfuel",
        &[("X-EFBX-Access", &token)],
        br#"{"LEFT": {"Level": 3000}, "RIGHT": {"Level": 1000}, "duration": 0}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["strategy"], serde_json::json!("genericMsfsTanks"));
    assert_eq!(body["mode"], serde_json::json!("instant"));
    assert_eq!(body["requestedTotalKg"], serde_json::json!(4000.0));

    // The original refuses a body that it cannot read.
    let invalid = http_post(
        server.local_addr,
        "/efbx/simdata/setfuel",
        &[("X-EFBX-Access", &token)],
        b"not json",
    );
    assert_eq!(invalid.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&invalid.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_json"));

    server.shutdown();
}

#[test]
fn reports_the_state_of_the_refuelling() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original reports an idle meter before the first order.
    let idle = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/fuelingstatus",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(idle.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&idle.body).expect("valid status JSON");
    assert_eq!(body["Active"], serde_json::json!(false));
    assert_eq!(body["TaskRunning"], serde_json::json!(false));
    assert_eq!(body["UpliftedKg"], serde_json::json!(0.0));
    assert_eq!(body["meterStart"], serde_json::json!(0.0));
    assert_eq!(body["meterOrdered"], serde_json::json!(0.0));
    assert_eq!(body["totalOrderedKG"], serde_json::json!(0.0));
    assert_eq!(body["request_id"], serde_json::json!(""));
    assert_eq!(body["RequestId"], serde_json::json!(""));
    assert_eq!(body["FuelVerificationComplete"], serde_json::json!(false));
    assert_eq!(body["FuelAlreadyAtTarget"], serde_json::json!(false));
    assert_eq!(body["PayloadProgressAvailable"], serde_json::json!(false));
    // The original publishes the state of the broadcast of the two PMDG
    // aircraft, even before it reads the unit of the weight of either.
    let pmdg = body["PmdgSdkData"]
        .as_array()
        .expect("the state of the two aircraft");
    assert_eq!(pmdg.len(), 2);
    assert_eq!(pmdg[0]["Aircraft"], serde_json::json!("pmdg_737"));
    assert_eq!(pmdg[0]["DisplayName"], serde_json::json!("PMDG 737"));
    assert_eq!(pmdg[0]["OptionsFile"], serde_json::json!("737_Options.ini"));
    assert_eq!(pmdg[0]["Checked"], serde_json::json!(false));
    assert_eq!(pmdg[0]["BroadcastAvailable"], serde_json::json!(false));
    assert_eq!(pmdg[0]["BroadcastMissing"], serde_json::json!(false));
    assert_eq!(pmdg[0]["Unit"], serde_json::json!("unknown"));
    assert_eq!(pmdg[1]["Aircraft"], serde_json::json!("pmdg_777"));
    assert_eq!(pmdg[1]["OptionsFile"], serde_json::json!("777_Options.ini"));
    assert_eq!(body["WarningCode"], serde_json::json!(""));
    assert_eq!(body["Warning"], serde_json::json!(""));

    // The original remembers the fuel that the aircraft had and the fuel
    // that the operator ordered.
    let ordered = http_post(
        server.local_addr,
        "/efbx/simdata/setfuel",
        &[("X-EFBX-Access", &token)],
        br#"{"LEFT": {"Level": 3000}, "RIGHT": {"Level": 3000}, "duration": 0}"#,
    );
    assert_eq!(ordered.status, 200);

    let status = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/fuelingstatus",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(status.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&status.body).expect("valid status JSON");
    assert_eq!(body["meterStart"], serde_json::json!(2000.0));
    assert_eq!(body["meterOrdered"], serde_json::json!(6000.0));
    assert_eq!(body["totalOrderedKG"], serde_json::json!(6000.0));

    server.shutdown();
}

#[test]
fn associates_the_order_of_the_fuel_with_the_plan_of_simbrief() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original refuses a body without the identifier of the plan.
    let missing = http_post(
        server.local_addr,
        "/efbx/simdata/fuelingplan",
        &[("X-EFBX-Access", &token)],
        br#"{"action": "associate"}"#,
    );
    assert_eq!(missing.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&missing.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("missing_request_id"));
    assert_eq!(
        body["detail"],
        serde_json::json!("Send the SimBrief request_id.")
    );

    // The original refuses an action that it does not know.
    let unknown = http_post(
        server.local_addr,
        "/efbx/simdata/fuelingplan",
        &[("X-EFBX-Access", &token)],
        br#"{"request_id": "plan-1", "action": "retire"}"#,
    );
    assert_eq!(unknown.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&unknown.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_action"));
    assert_eq!(
        body["detail"],
        serde_json::json!("Use associate or reset_if_different.")
    );

    // The original associates the order with the plan of SimBrief.
    let associated = http_post(
        server.local_addr,
        "/efbx/simdata/fuelingplan",
        &[("X-EFBX-Access", &token)],
        br#"{"request_id": "plan-1", "action": "associate"}"#,
    );
    assert_eq!(associated.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&associated.body).expect("valid plan JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["reset"], serde_json::json!(false));
    assert_eq!(body["request_id"], serde_json::json!("plan-1"));

    let status = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/fuelingstatus",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value = serde_json::from_slice(&status.body).expect("valid status JSON");
    assert_eq!(body["request_id"], serde_json::json!("plan-1"));

    // The original forgets the order when the plan of SimBrief changed.
    let changed = http_post(
        server.local_addr,
        "/efbx/simdata/fuelingplan",
        &[("X-EFBX-Access", &token)],
        br#"{"request_id": "plan-2", "action": "reset_if_different"}"#,
    );
    assert_eq!(changed.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&changed.body).expect("valid plan JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["reset"], serde_json::json!(true));
    assert_eq!(body["previous_request_id"], serde_json::json!("plan-1"));
    // The original clears the identifier of the order when it resets it.
    assert_eq!(body["request_id"], serde_json::json!(""));

    // The original keeps the order when the plan of SimBrief is the same.
    let same = http_post(
        server.local_addr,
        "/efbx/simdata/fuelingplan",
        &[("X-EFBX-Access", &token)],
        br#"{"request_id": "plan-2", "action": "reset_if_different"}"#,
    );
    assert_eq!(same.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&same.body).expect("valid plan JSON");
    assert_eq!(body["reset"], serde_json::json!(false));
    assert_eq!(body["previous_request_id"], serde_json::json!(""));
    assert_eq!(body["request_id"], serde_json::json!(""));

    // The loadsheet keeps the plan of SimBrief of the flight.
    let loadsheet = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/finalloadsheet",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value =
        serde_json::from_slice(&loadsheet.body).expect("valid loadsheet JSON");
    assert_eq!(body["request_id"], serde_json::json!("plan-2"));

    server.shutdown();
}

#[test]
fn cancels_the_order_of_the_fuel_and_resets_the_uplift() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let cancelled = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/cancelfueling",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(cancelled.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&cancelled.body).expect("valid cancel JSON");
    assert_eq!(body["cancelled"], serde_json::json!(true));

    let reset = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/resetuplift",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(reset.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&reset.body).expect("valid reset JSON");
    assert_eq!(body["reset"], serde_json::json!(true));
    assert_eq!(body["Active"], serde_json::json!(false));
    assert_eq!(body["TaskRunning"], serde_json::json!(false));
    assert_eq!(body["UpliftedKg"], serde_json::json!(0));
    assert_eq!(body["meterStart"], serde_json::json!(0));
    assert_eq!(body["meterOrdered"], serde_json::json!(0));
    assert_eq!(body["totalOrderedKG"], serde_json::json!(0));
    assert_eq!(body["request_id"], serde_json::json!(""));
    assert_eq!(body["RequestId"], serde_json::json!(""));

    server.shutdown();
}

#[test]
fn reports_the_final_loadsheet_of_the_flight() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/finalloadsheet",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid loadsheet JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["request_id"], serde_json::json!(""));
    assert_eq!(body["FuelOrdered"], serde_json::json!(false));
    assert_eq!(body["FuelComplete"], serde_json::json!(false));
    assert_eq!(body["Ready"], serde_json::json!(false));
    assert_eq!(body["Issued"], serde_json::json!(false));
    assert_eq!(body["OperationPhase"], serde_json::json!("idle"));
    assert_eq!(body["CanCancel"], serde_json::json!(false));
    assert_eq!(body["CanOrder"], serde_json::json!(true));
    assert!(body["Snapshot"].is_null());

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
fn refuses_a_payload_order_without_a_mode() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"zfwKg": 30000}"#,
    );
    // A zero fuel weight on its own is a mode of the original, but it lies
    // below the empty weight of the aircraft.
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("zfw_below_empty_weight"));

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"payloadWeightKg": 1000, "zfwKg": 50000}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_payload_mode"));

    server.shutdown();
}

#[test]
fn writes_the_payload_of_the_aircraft() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"payloadWeightKg": 1000}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid payload JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["route"], serde_json::json!("generic_msfs_stations"));
    assert_eq!(body["inputMode"], serde_json::json!("totalPayload"));
    assert_eq!(body["emptyWeightKg"], serde_json::json!(40000.0));
    assert_eq!(body["requestedPayloadKg"], serde_json::json!(1000.0));
    assert_eq!(body["appliedPayloadKg"], serde_json::json!(1000.0));
    assert_eq!(body["appliedZfwKg"], serde_json::json!(41000.0));

    server.shutdown();
}

#[test]
fn writes_the_zero_fuel_weight_of_the_tfdi_md11() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_payload_aircraft(
        &frontend,
        "tfdi-md11",
        FakeAircraft::new().with_zfw_kg(50_000.0),
    );
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"zfwKg": 50000}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid payload JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["route"], serde_json::json!("tfdi_md11_zfw"));
    assert_eq!(body["routeLabel"], serde_json::json!("TFDi MD-11"));
    assert_eq!(body["matchedBy"], serde_json::json!("AircraftFolder"));
    assert_eq!(body["inputMode"], serde_json::json!("zfw"));
    assert_eq!(body["strategy"], serde_json::json!("tfdiMd11EfbZfwLvar"));
    assert_eq!(body["transport"], serde_json::json!("SimConnect LVAR"));
    assert_eq!(body["plannedZfwKg"], serde_json::json!(50000.0));
    assert_eq!(body["appliedZfwKg"], serde_json::json!(50000.0));
    assert_eq!(body["appliedPayloadKg"], serde_json::json!(10000.0));
    assert_eq!(body["zfwMatched"], serde_json::json!(true));
    assert_eq!(body["zfwToleranceKg"], serde_json::json!(22.6796185));

    // The original writes the amount in pounds into the register of the
    // electronic flight bag of the aircraft and pulses the register that
    // tells the aircraft that it may apply the load.
    let variables = aircraft.variables();
    assert_eq!(
        variables[0],
        (
            "L:MD11_EFB_PAYLOAD_ZFW".to_owned(),
            50_000.0 * 2.204_622_621_85
        )
    );
    assert_eq!(variables[1], ("L:MD11_EFB_READ_READY".to_owned(), 0.0));
    assert_eq!(variables[2], ("L:MD11_EFB_READ_READY".to_owned(), 1.0));

    // The original publishes the state of the zero fuel weight, so that the
    // route of the state of the fuel may show it.
    let status = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/fuelingstatus",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(status.status, 200);
    let state: serde_json::Value =
        serde_json::from_slice(&status.body).expect("valid fueling status JSON");
    assert_eq!(state["PayloadZfw"]["State"], serde_json::json!("matched"));
    assert_eq!(state["PayloadZfw"]["TargetKg"], serde_json::json!(50000.0));
    assert_eq!(state["PayloadRoute"], serde_json::json!("tfdi_md11_zfw"));

    server.shutdown();
}

#[test]
fn writes_the_event_of_the_zero_fuel_weight_of_the_inibuilds_a350() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_payload_aircraft(
        &frontend,
        "inibuilds-a350",
        FakeAircraft::new().with_zfw_kg(50_000.0),
    );
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"zfwKg": 50000}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid payload JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["route"], serde_json::json!("inibuilds_a350_setzfw"));
    assert_eq!(body["strategy"], serde_json::json!("iniA350SetZfw"));
    assert_eq!(body["transport"], serde_json::json!("SimConnect event"));
    assert_eq!(body["plannedZfwKg"], serde_json::json!(50000.0));
    assert_eq!(body["appliedZfwKg"], serde_json::json!(50000.0));
    assert_eq!(body["zfwMatched"], serde_json::json!(true));
    assert_eq!(body["zfwToleranceKg"], serde_json::json!(1.0));

    // The original sends the event with the amount in kilograms in the group
    // of the events of the PMDG aircraft.
    assert_eq!(
        aircraft.events(),
        vec![(32, "INIB.SET_ZFW".to_owned(), 50_000, 1)]
    );

    server.shutdown();
}

#[test]
fn writes_the_weights_of_the_bluebird_757_into_its_local_variables() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) =
        start_with_payload_aircraft(&frontend, "bbs-757", FakeAircraft::new());
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"passengerCount": 10, "cargoWeightKg": 1000}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid payload JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["route"], serde_json::json!("bbs_757_lvars"));
    assert_eq!(
        body["strategy"],
        serde_json::json!("bbs757PassengerCargoLvars")
    );
    assert_eq!(body["transport"], serde_json::json!("SimConnect LVAR"));
    assert_eq!(body["emptyWeightKg"], serde_json::json!(40000.0));
    assert_eq!(body["requestedPayloadKg"], serde_json::json!(1800.0));
    assert_eq!(body["appliedPayloadKg"], serde_json::json!(1800.0));
    assert_eq!(body["appliedZfwKg"], serde_json::json!(41800.0));
    assert_eq!(body["passengerWeightKg"], serde_json::json!(800.0));
    assert_eq!(body["cargoWeightKg"], serde_json::json!(1000.0));
    assert_eq!(body["passengerCount"], serde_json::json!(10));

    // The original writes both weights in pounds.
    let variables = aircraft.variables();
    assert_eq!(
        variables[0],
        (
            "L:BBS_EFBX_SET_PAX_WEIGHT_LBS".to_owned(),
            800.0 * 2.204_622_621_85
        )
    );
    assert_eq!(
        variables[1],
        (
            "L:BBS_EFBX_SET_CARGO_WEIGHT_LBS".to_owned(),
            1_000.0 * 2.204_622_621_85
        )
    );

    server.shutdown();
}

#[test]
fn refuses_the_payload_of_the_bluebird_757_without_a_split() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) =
        start_with_payload_aircraft(&frontend, "bbs-757", FakeAircraft::new());
    let token = shell_token(&server);

    // The original refuses a combined payload, because it cannot tell the
    // split of the passengers and of the cargo.
    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"payloadWeightKg": 1000}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("bbs_payload_split_required")
    );

    server.shutdown();
}

#[test]
fn writes_the_zero_fuel_weight_of_the_pmdg_737_through_its_cdu() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) =
        start_with_payload_aircraft(&frontend, "pmdg-737", FakeAircraft::new());
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"zfwKg": 50000}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid payload JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["route"], serde_json::json!("pmdg_737_cdu_zfw"));
    assert_eq!(
        body["strategy"],
        serde_json::json!("pmdg737CduFsActionsPayload")
    );
    assert_eq!(body["inputMode"], serde_json::json!("zfw"));
    assert_eq!(body["plannedZfwKg"], serde_json::json!(50000.0));
    assert_eq!(body["commandedZfwKg"], serde_json::json!(50000.0));
    // The original reads the amount in pounds out of the variable of the
    // aircraft and converts it back into kilograms, so the reading lies a
    // little above the amount that the CDU received.
    let applied = body["appliedZfwKg"]
        .as_f64()
        .expect("the zero fuel weight of the aircraft");
    assert!((applied - 50_000.0).abs() < 0.001);
    let applied_payload = body["appliedPayloadKg"]
        .as_f64()
        .expect("the payload of the aircraft");
    assert!((applied_payload - 10_000.0).abs() < 0.001);
    assert_eq!(body["zfwMatched"], serde_json::json!(true));
    assert_eq!(body["capacityLimited"], serde_json::json!(false));

    // The original walks the menu of the aircraft to the page of the payload
    // and writes the amount in thousands of the unit of the aircraft.
    let keys: Vec<u32> = aircraft
        .cdu_keys()
        .into_iter()
        .map(|(_, event)| event)
        .collect();
    assert!(keys.contains(&70_255), "the menu of the CDU: {keys:?}");
    assert!(keys.contains(&70_248), "the page of the actions: {keys:?}");
    assert!(keys.contains(&70_239), "the page of the payload: {keys:?}");
    assert!(
        keys.contains(&70_245),
        "the key of the zero fuel weight: {keys:?}"
    );

    server.shutdown();
}

#[test]
fn refuses_the_payload_of_an_aircraft_whose_adapter_is_not_ported() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix");
    // The original answers the Fenix aircraft with the service of the
    // simulator of the aircraft. The port needs that service too.
    server.set_fenix_graphql_url(Some("http://127.0.0.1:1/graphql".to_owned()));
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"passengerCount": 10, "cargoWeightKg": 1000}"#,
    );
    assert_eq!(response.status, 503);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("fenix_graphql_unavailable")
    );
    assert!(body["detail"]
        .as_str()
        .expect("the message of the failure")
        .contains("The Fenix service on localhost:8083 could not be reached."));

    server.shutdown();
}

/// The payload stations of the iniBuilds A380.
///
/// The original reads the stations of the aircraft out of the simulator. The
/// A380 holds its cargo in the stations three to five and its passengers in
/// the stations six to twelve.
fn a380_payload_stations() -> Vec<openefb_server::PayloadStation> {
    (3..=12)
        .map(|index| openefb_server::PayloadStation {
            index,
            name: if index <= 5 {
                format!("Hold {index}")
            } else {
                format!("Cabin {index}")
            },
            weight_pounds: 0.0,
        })
        .collect()
}

/// The payload stations of the iFly 737 MAX.
///
/// The original reads the stations of the aircraft out of the simulator. The
/// iFly 737 MAX holds its passengers in the stations one to seven and its
/// cargo in the stations eight and nine.
fn ifly_payload_stations() -> Vec<openefb_server::PayloadStation> {
    (1..=9)
        .map(|index| openefb_server::PayloadStation {
            index,
            name: if index <= 7 {
                format!("Cabin {index}")
            } else {
                format!("Hold {index}")
            },
            weight_pounds: 0.0,
        })
        .collect()
}

#[test]
fn writes_the_payload_of_the_inibuilds_a380_into_its_stations() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_payload_aircraft(
        &frontend,
        "inibuilds-a380",
        FakeAircraft::new().with_payload_stations(a380_payload_stations()),
    );
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"payloadWeightKg": 10000}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid payload JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["route"], serde_json::json!("inibuilds_a380_stations"));
    assert_eq!(body["routeLabel"], serde_json::json!("iniBuilds A380"));
    assert_eq!(body["inputMode"], serde_json::json!("totalPayload"));
    // The original derives the zero fuel weight of the order out of the
    // weight that the aircraft carries outside of its stations.
    assert_eq!(body["plannedZfwKg"], serde_json::json!(50000.0));
    assert_eq!(body["appliedZfwKg"], serde_json::json!(50000.0));
    assert_eq!(body["appliedPayloadKg"], serde_json::json!(10000.0));
    // The original divides the flexible weight of the load between the
    // passengers and the cargo.
    assert_eq!(body["passengerCount"], serde_json::json!(53));
    assert_eq!(body["zfwMatched"], serde_json::json!(true));
    assert_eq!(body["zfwToleranceKg"], serde_json::json!(1.0));

    // The original writes the load into the ten stations of the aircraft.
    let writes = aircraft
        .written_payload
        .lock()
        .map(|payload| payload.clone())
        .unwrap_or_default();
    assert_eq!(writes.len(), 10);
    let total = writes.iter().map(|(_, weight)| *weight).sum::<f64>();
    assert!((total - 10_000.0).abs() < 0.001);
    for index in 3..=12 {
        assert!(
            writes.iter().any(|(written, _)| *written == index),
            "the station {index}: {writes:?}"
        );
    }

    // The original publishes the state of the zero fuel weight, so that the
    // route of the state of the fuel may show it.
    let status = http_request(
        server.local_addr,
        "GET",
        "/efbx/simdata/fuelingstatus",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(status.status, 200);
    let state: serde_json::Value =
        serde_json::from_slice(&status.body).expect("valid fueling status JSON");
    assert_eq!(state["PayloadZfw"]["State"], serde_json::json!("matched"));
    assert_eq!(
        state["PayloadRoute"],
        serde_json::json!("inibuilds_a380_stations")
    );

    server.shutdown();
}

#[test]
fn writes_the_payload_of_the_ifly_737_max_into_its_stations() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_payload_aircraft(
        &frontend,
        "ifly-737-max",
        FakeAircraft::new().with_payload_stations(ifly_payload_stations()),
    );
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"zfwKg": 50000}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid payload JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["route"], serde_json::json!("ifly_737max_zfw"));
    assert_eq!(body["routeLabel"], serde_json::json!("iFly 737 MAX 8"));
    assert_eq!(body["inputMode"], serde_json::json!("zfw"));
    assert_eq!(body["plannedZfwKg"], serde_json::json!(50000.0));
    assert_eq!(body["appliedZfwKg"], serde_json::json!(50000.0));
    assert_eq!(body["appliedPayloadKg"], serde_json::json!(10000.0));
    // The original gives every passenger eighty-eight kilograms and divides
    // the load of the order by the weight that it shares between a passenger
    // and the cargo.
    assert_eq!(body["passengerCount"], serde_json::json!(92));
    assert_eq!(body["passengerWeightPerPersonKg"], serde_json::json!(88.0));
    assert_eq!(body["zfwMatched"], serde_json::json!(true));
    assert_eq!(body["zfwToleranceKg"], serde_json::json!(1.0));

    // The original writes the nine stations of the aircraft in one structure
    // of the simulator. The port writes them one by one.
    let writes = aircraft
        .written_payload
        .lock()
        .map(|payload| payload.clone())
        .unwrap_or_default();
    assert_eq!(writes.len(), 9);
    let total = writes.iter().map(|(_, weight)| *weight).sum::<f64>();
    assert!((total - 10_000.0).abs() < 0.001);
    let passengers = writes
        .iter()
        .filter(|(index, _)| *index <= 7)
        .map(|(_, weight)| *weight)
        .sum::<f64>();
    assert!((passengers - 92.0 * 88.0).abs() < 0.001);
    let forward = writes
        .iter()
        .find(|(index, _)| *index == 8)
        .map(|(_, weight)| *weight)
        .expect("the forward hold");
    assert!((forward - 1_904.0 * 0.417_747_358_309_318).abs() < 0.001);

    server.shutdown();
}

#[test]
fn writes_the_payload_of_the_fenix_aircraft_through_its_service() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) =
        start_with_payload_aircraft(&frontend, "fenix-aircraft", FakeAircraft::new());
    let token = shell_token(&server);

    // The original reads the capacity of the cabin and the seats that its
    // electronic flight bag booked before it writes the load.
    let booked = std::iter::once("true".to_owned())
        .chain(std::iter::repeat_n("true".to_owned(), 3))
        .chain(std::iter::repeat_n("false".to_owned(), 176))
        .collect::<Vec<_>>()
        .join(",");
    let service = MockFenix::start(vec![
        (
            "EfbxPassengerCapacity".to_owned(),
            r#"{"data":{"dataRef":{"z1":{"value":180},"z2":{"value":0},"z3":{"value":0},"z4":{"value":0}}}}"#
                .to_owned(),
        ),
        (
            "fenix.efb.passengers.booked.string".to_owned(),
            format!(r#"{{"data":{{"dataRef":{{"booked":{{"value":"{booked}"}}}}}}}}"#),
        ),
        (
            "EfbxSetPayload".to_owned(),
            r#"{"data":{"dataRef":{"passengers":"true","forwardCargo":1,"aftCargo":1,"bulkCargo":1}}}"#
                .to_owned(),
        ),
    ]);
    server.set_fenix_graphql_url(Some(format!("http://{}/graphql", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/setpayload",
        &[("X-EFBX-Access", &token)],
        br#"{"passengerCount": 4, "cargoWeightKg": 1000}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid payload JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["route"], serde_json::json!("fenix_graphql"));
    assert_eq!(
        body["strategy"],
        serde_json::json!("fenixGraphQlLoadedPayload")
    );
    assert_eq!(body["inputMode"], serde_json::json!("passengerCargoSplit"));
    assert_eq!(body["requestedPassengerCount"], serde_json::json!(4));
    assert_eq!(body["appliedPassengerCount"], serde_json::json!(4));
    assert_eq!(body["passengerCapacity"], serde_json::json!(180));
    assert_eq!(body["passengerCountClamped"], serde_json::json!(false));
    // The original splits the cargo between the three holds of the aircraft.
    assert_eq!(body["cargoWeightKg"], serde_json::json!(1000.0));
    assert_eq!(body["forwardCargoKg"], serde_json::json!(423.7));
    assert_eq!(body["aftCargoKg"], serde_json::json!(423.7));
    assert_eq!(body["bulkCargoKg"], serde_json::json!(152.5));

    // The original writes the seats of the cabin and the weight of the three
    // holds with one mutation.
    let requests = service.requests();
    let mutation = requests
        .iter()
        .find(|request| request.contains("EfbxSetPayload"))
        .expect("the mutation of the load");
    assert!(
        mutation.contains(r#""occupiedSeats":"true,true,true,true,false"#),
        "the seats of the cabin: {mutation}"
    );
    assert!(
        mutation.contains(r#""forwardCargoKg":423.728813559322"#),
        "the forward hold: {mutation}"
    );
    assert!(
        mutation.contains(r#""bulkCargoKg":152.54237288135593"#),
        "the bulk hold: {mutation}"
    );

    server.shutdown();
}

/// The body of a door command of the test aircraft.
fn door_body(section: &str, open: bool) -> String {
    serde_json::json!({
        "section": section,
        "open": open,
        "aircraftTitle": "Test Aircraft",
        "aircraftFolder": "test-aircraft",
    })
    .to_string()
}

#[test]
fn refuses_a_door_command_without_a_section() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original requires a boolean open value and a section.
    let response = http_post(
        server.local_addr,
        "/efbx/doors/set",
        &[("X-EFBX-Access", &token)],
        br#"{"open": true}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("A door section and boolean open value are required.")
    );

    let response = http_post(
        server.local_addr,
        "/efbx/doors/set",
        &[("X-EFBX-Access", &token)],
        br#"{"section": "point_0", "open": "yes"}"#,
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
fn refuses_a_door_command_for_another_aircraft() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let body = serde_json::json!({
        "section": "point_0",
        "open": true,
        "aircraftTitle": "Another Aircraft",
        "aircraftFolder": "test-aircraft",
    })
    .to_string();
    let response = http_post(
        server.local_addr,
        "/efbx/doors/set",
        &[("X-EFBX-Access", &token)],
        body.as_bytes(),
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Aircraft changed or is not ready on the ground. Refresh and try again.")
    );

    server.shutdown();
}

#[test]
fn refuses_a_door_without_a_control_mapping() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/doors/set",
        &[("X-EFBX-Access", &token)],
        door_body("point_9", true).as_bytes(),
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("This door has no supported control mapping.")
    );

    server.shutdown();
}

#[test]
fn accepts_a_door_command() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_fake_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/doors/set",
        &[("X-EFBX-Access", &token)],
        door_body("point_0", true).as_bytes(),
    );
    assert_eq!(response.status, 202);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid door JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["accepted"], serde_json::json!(true));
    assert_eq!(body["completed"], serde_json::json!(false));
    assert_eq!(body["section"], serde_json::json!("point_0"));
    assert_eq!(body["open"], serde_json::json!(true));
    assert!(body["commandId"].as_i64().expect("a command number") >= 1);

    // The original sends the command to the simulator in the background.
    let mut doors = Vec::new();
    for _ in 0..100 {
        doors = aircraft.doors();
        if !doors.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        doors,
        vec![("msfs2024_native".to_owned(), "point_0".to_owned(), true)]
    );

    server.shutdown();
}

#[test]
fn refuses_an_unknown_external_equipment_item() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/doors/equipment/release",
        &[("X-EFBX-Access", &token)],
        br#"{"equipment": "stairs_middle"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Unknown external equipment item.")
    );

    server.shutdown();
}

#[test]
fn refuses_the_release_of_the_equipment_of_another_aircraft() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let body = serde_json::json!({
        "equipment": "stairs_forward",
        "aircraftTitle": "Test Aircraft",
        "aircraftFolder": "test-aircraft",
    })
    .to_string();
    let response = http_post(
        server.local_addr,
        "/efbx/doors/equipment/release",
        &[("X-EFBX-Access", &token)],
        body.as_bytes(),
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("The PMDG 737 is not ready or has changed. Refresh and try again.")
    );

    server.shutdown();
}

#[test]
fn refuses_a_ground_power_command_without_a_boolean() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/ground-equipment/gpu",
        &[("X-EFBX-Access", &token)],
        br#"{"connected": "yes"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("connected must be true or false.")
    );

    server.shutdown();
}

#[test]
fn switches_the_ground_power_unit_through_a_local_variable() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_fake_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let body = serde_json::json!({
        "connected": true,
        "aircraftTitle": "Test Aircraft",
        "aircraftFolder": "test-aircraft",
    })
    .to_string();
    let response = http_post(
        server.local_addr,
        "/efbx/ground-equipment/gpu",
        &[("X-EFBX-Access", &token)],
        body.as_bytes(),
    );
    assert_eq!(response.status, 202);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid ground power JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["accepted"], serde_json::json!(true));
    assert_eq!(body["connected"], serde_json::json!(true));
    assert_eq!(body["monitor"], serde_json::json!("L:TEST_GPU"));
    assert_eq!(body["value"], serde_json::json!(1.0));
    assert_eq!(aircraft.variables(), vec![("L:TEST_GPU".to_owned(), 1.0)]);

    server.shutdown();
}

#[test]
fn reports_that_the_doors_of_the_fenix_aircraft_are_not_ready() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/doors/fenix/state",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 409);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("fenix_not_ready"));

    server.shutdown();
}

#[test]
fn refuses_the_state_of_the_fenix_doors_with_another_method() {
    let frontend = TestFrontend::create();
    let mut server = start_with_aircraft(&frontend);

    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original registers the route for GET only, so the access policy
    // of the connector refuses a POST before the handler of the route sees
    // it. The handler of the original answers 405 when the policy lets the
    // request through in the audit mode.
    let response = http_post(
        server.local_addr,
        "/efbx/doors/fenix/state",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 403);
    assert_eq!(
        response.header("x-efbx-access-error"),
        Some("page_not_allowed")
    );

    server.shutdown();
}

#[test]
fn publishes_the_catalogue_of_the_application_store() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original resolves the stream of the account before it asks the
    // store for the catalogue.
    let backend = MockBackend::start(vec![
        (
            "POST /version/checkVersion.php".to_owned(),
            r#"{"success":true,"deviceKnown":true,"userGroup":0}"#.to_owned(),
        ),
        (
            "GET /php/getAppStoreData.php".to_owned(),
            r#"{"apps":[{"id":"RMLITE","folderName":"routemanuallite"},{"id":"EBRIEF","folderName":"ebrief"}]}"#
                .to_owned(),
        ),
    ]);
    server.set_session_service(Arc::new(mock_session_service(backend.address)));
    server.set_cloud_endpoints(
        Some(format!(
            "http://{}/php/getAppStoreData.php",
            backend.address
        )),
        None,
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/apps/catalogue",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid catalogue JSON");
    let apps = body["apps"].as_array().expect("the applications");
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0]["id"], serde_json::json!("EBRIEF"));

    let requests = backend.requests();
    assert!(requests
        .iter()
        .any(|request| request.contains("GET /php/getAppStoreData.php?stream=public")));
    // The client of the original writes the name of the header in lower case.
    assert!(requests.iter().any(|request| request
        .to_ascii_lowercase()
        .contains("authorization: bearer stored-access-token")));

    server.shutdown();
}

#[test]
fn relays_the_routes_of_the_billing_account() {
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

    let service = MockOrigin::start(vec![
        MockAnswer::json(
            "GET",
            "/billing/revision-paddle.php",
            200,
            r#"{"success":true,"revision":7}"#,
        ),
        MockAnswer::json(
            "POST",
            "/billing/create-paddle-portal.php",
            200,
            r#"{"success":true,"url":"https://portal.invalid"}"#,
        ),
        MockAnswer::json(
            "POST",
            "/billing/create-paddle-transaction.php",
            200,
            r#"{"success":true,"id":"tx-1"}"#,
        ),
        MockAnswer::json(
            "POST",
            "/billing/preview-paddle-upgrade.php",
            200,
            r#"{"success":true,"amount":1000}"#,
        ),
    ]);
    server.set_billing_api_origin(Some(format!("http://{}/billing/", service.address)));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/billing/revision",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid revision JSON");
    assert_eq!(body["revision"], serde_json::json!(7));

    let response = http_post(
        server.local_addr,
        "/efbx/billing/payment-method-portal",
        &[("X-EFBX-Access", &token)],
        br#"{"flow":"cancel"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid portal JSON");
    assert_eq!(body["url"], serde_json::json!("https://portal.invalid"));

    let response = http_post(
        server.local_addr,
        "/efbx/billing/checkout",
        &[("X-EFBX-Access", &token)],
        br#"{"plan":"premium_monthly"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid checkout JSON");
    assert_eq!(body["id"], serde_json::json!("tx-1"));

    let response = http_post(
        server.local_addr,
        "/efbx/billing/upgrade-preview",
        &[("X-EFBX-Access", &token)],
        br#"{"plan":"premium_annual"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid preview JSON");
    assert_eq!(body["amount"], serde_json::json!(1000));

    let requests = service.requests();
    assert_eq!(requests.len(), 4);
    for request in &requests {
        let recorded = request.to_ascii_lowercase();
        assert!(
            recorded.contains("authorization: bearer stored-access-token"),
            "the original sends the access code of the account: {request}"
        );
    }
    assert!(requests
        .iter()
        .any(|request| request.starts_with("GET /billing/revision-paddle.php")));
    assert!(requests.iter().any(|request| request
        .starts_with("POST /billing/create-paddle-portal.php")
        && request.contains(r#""flow":"cancel""#)));
    assert!(requests.iter().any(|request| request
        .starts_with("POST /billing/create-paddle-transaction.php")
        && request.contains(r#""plan":"premium_monthly""#)));
    assert!(requests.iter().any(|request| request
        .starts_with("POST /billing/preview-paddle-upgrade.php")
        && request.contains(r#""plan":"premium_annual""#)));

    server.shutdown();
}

#[test]
fn refuses_the_routes_of_the_billing_account_without_an_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(app_data.join("Settings.json"), br#"{"root":{}}"#).expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/billing/revision",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("Not signed in"));

    let response = http_post(
        server.local_addr,
        "/efbx/billing/checkout",
        &[("X-EFBX-Access", &token)],
        br#"{"plan":"premium_monthly"}"#,
    );
    assert_eq!(response.status, 401);

    server.shutdown();
}

#[test]
fn refuses_the_payment_of_a_plan_that_the_body_does_not_name() {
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

    let service = MockOrigin::start(vec![MockAnswer::json(
        "POST",
        "/billing/create-paddle-transaction.php",
        200,
        r#"{"success":true}"#,
    )]);
    server.set_billing_api_origin(Some(format!("http://{}/billing/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/billing/checkout",
        &[("X-EFBX-Access", &token)],
        br#"{}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_plan"));

    // The original only accepts the two plans of the premium account for the
    // preview of the upgrade.
    let response = http_post(
        server.local_addr,
        "/efbx/billing/upgrade-preview",
        &[("X-EFBX-Access", &token)],
        br#"{"plan":"premium_weekly"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_plan"));

    // The original refuses a flow that it does not know.
    let response = http_post(
        server.local_addr,
        "/efbx/billing/payment-method-portal",
        &[("X-EFBX-Access", &token)],
        br#"{"flow":"destroy"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_portal_flow"));

    assert!(service.requests().is_empty());

    server.shutdown();
}

#[test]
fn relays_the_routes_of_the_link_of_discord() {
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

    let service = MockOrigin::start(vec![
        MockAnswer::json("GET", "/discord/status.php", 200, r#"{"success":true}"#),
        MockAnswer::json(
            "GET",
            "/discord/screenshotDestinations.php",
            200,
            r#"{"success":true}"#,
        ),
        MockAnswer::json("POST", "/discord/connect.php", 200, r#"{"success":true}"#),
        MockAnswer::json(
            "POST",
            "/discord/disconnect.php",
            200,
            r#"{"success":true}"#,
        ),
        MockAnswer::json(
            "POST",
            "/discord/openDiscordLaunch.php",
            200,
            r#"{"success":true}"#,
        ),
    ]);
    server.set_discord_origins(Some(format!("http://{}/discord/", service.address)), None);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/discord/status",
        &[("X-EFBX-Access", &token), ("X-EFBX-Discord-UI", "1")],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/discord/screenshot-destinations?guild=123456789012345",
        &[("X-EFBX-Access", &token), ("X-EFBX-Discord-UI", "1")],
    );
    assert_eq!(response.status, 200);

    for route in [
        "/efbx/discord/connect",
        "/efbx/discord/disconnect",
        "/efbx/discord/open",
    ] {
        let response = http_post(
            server.local_addr,
            route,
            &[("X-EFBX-Access", &token), ("X-EFBX-Discord-UI", "1")],
            b"{}",
        );
        assert_eq!(response.status, 200, "the route {route} is relayed");
    }

    let requests = service.requests();
    assert_eq!(requests.len(), 5);
    assert!(requests
        .iter()
        .any(|request| request.starts_with("GET /discord/status.php")));
    assert!(requests.iter().any(|request| request
        .starts_with("GET /discord/screenshotDestinations.php?guild=123456789012345")));
    assert!(requests
        .iter()
        .any(|request| request.starts_with("POST /discord/connect.php")));
    assert!(requests
        .iter()
        .any(|request| request.starts_with("POST /discord/disconnect.php")));
    assert!(requests
        .iter()
        .any(|request| request.starts_with("POST /discord/openDiscordLaunch.php")));
    for request in &requests {
        let recorded = request.to_ascii_lowercase();
        assert!(
            recorded.contains("authorization: bearer stored-access-token"),
            "the original sends the access code of the account: {request}"
        );
    }

    server.shutdown();
}

#[test]
fn refuses_the_routes_of_the_link_of_discord_that_the_frontend_does_not_ask_for() {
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

    // The original refuses a request that does not come from the frontend of
    // Discord.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/discord/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("Invalid Discord request"));

    // The original refuses a server of Discord that it does not know.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/discord/screenshot-destinations?guild=12",
        &[("X-EFBX-Access", &token), ("X-EFBX-Discord-UI", "1")],
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("Invalid Discord server"));

    // The original refuses a reading of a route that changes the link, and
    // the policy of the connector refuses it before the route answers.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/discord/connect",
        &[("X-EFBX-Access", &token), ("X-EFBX-Discord-UI", "1")],
    );
    assert_eq!(response.status, 403);
    assert_eq!(
        response.header("x-efbx-access-error"),
        Some("page_not_allowed")
    );

    server.shutdown();
}

#[test]
fn shares_a_screenshot_in_discord() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"accessCode":"stored-access-token","loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));
    let screenshots = app_data.join("Screenshots");
    fs::create_dir_all(&screenshots).expect("create the folder of the screenshots");
    fs::write(screenshots.join("shot.png"), b"\x89PNG\r\n\x1a\n").expect("write the screenshot");

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let service = MockOrigin::start(vec![
        MockAnswer::json(
            "POST",
            "/discord/prepareScreenshotPost.php",
            200,
            r#"{"success":true,"ticket":"ticket-1","results":[]}"#,
        ),
        MockAnswer::bytes("POST", "/reserve", 204, "application/json", b""),
        MockAnswer::json(
            "POST",
            "/upload",
            200,
            r#"{"results":[{"success":true,"channelId":"123456789012345"}]}"#,
        ),
    ]);
    server.set_discord_origins(
        Some(format!("http://{}/discord/", service.address)),
        Some(format!("http://{}/", service.address)),
    );

    let response = http_post(
        server.local_addr,
        "/efbx/discord/post-screenshot",
        &[("X-EFBX-Access", &token), ("X-EFBX-Discord-UI", "1")],
        br#"{"id":"shot","caption":"hello"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));

    let requests = service.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests
        .iter()
        .any(|request| request.starts_with("POST /discord/prepareScreenshotPost.php")));
    assert!(requests
        .iter()
        .any(|request| request.starts_with("POST /reserve")));
    assert!(requests
        .iter()
        .any(|request| request.starts_with("POST /upload")));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_share_of_a_screenshot_that_does_not_exist() {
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

    let response = http_post(
        server.local_addr,
        "/efbx/discord/post-screenshot",
        &[("X-EFBX-Access", &token), ("X-EFBX-Discord-UI", "1")],
        br#"{"id":"missing","caption":"hello"}"#,
    );
    assert_eq!(response.status, 404);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("Screenshot not found"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn asks_the_backend_for_the_link_of_raven() {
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

    let service = MockOrigin::start(vec![MockAnswer::json(
        "POST",
        "/raven/link.php",
        200,
        r#"{"configured":true,"linked":true,"needsReconnect":false}"#,
    )]);
    server.set_raven_origin(Some(format!("http://{}/raven/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/raven/settings",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", &format!("http://{}", server.local_addr)),
            ("Sec-Fetch-Site", "same-origin"),
        ],
        br#"{"action":"status"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["configured"], serde_json::json!(true));
    assert_eq!(body["linked"], serde_json::json!(true));
    assert_eq!(body["desktop"], serde_json::json!(true));

    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /raven/link.php"));
    assert!(
        requests[0]
            .to_ascii_lowercase()
            .contains("authorization: bearer stored-access-token"),
        "the original sends the access code of the account: {}",
        requests[0]
    );

    let _ = fs::remove_dir_all(&app_data);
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
fn relays_the_key_of_the_developer() {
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

    let service = MockOrigin::start(vec![
        MockAnswer::json("GET", "/developer/keys.php", 200, r#"{"success":true}"#),
        MockAnswer::json("POST", "/developer/keys.php", 200, r#"{"success":true}"#),
        MockAnswer::json("DELETE", "/developer/keys.php", 200, r#"{"success":true}"#),
    ]);
    server.set_developer_origins(Some(format!("http://{}/developer/", service.address)), None);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/developer/key",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", &format!("http://{}", server.local_addr)),
        ],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));

    // The original accepts a change of the key only when the frontend marks
    // the request.
    let response = http_post(
        server.local_addr,
        "/efbx/developer/key",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", &format!("http://{}", server.local_addr)),
        ],
        b"{}",
    );
    assert_eq!(response.status, 403);

    let response = http_post(
        server.local_addr,
        "/efbx/developer/key",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", &format!("http://{}", server.local_addr)),
            ("X-EFBX-Developer-Key", "1"),
        ],
        b"{}",
    );
    assert_eq!(response.status, 200);

    let requests = service.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests
        .iter()
        .any(|request| request.starts_with("GET /developer/keys.php")));
    assert!(requests
        .iter()
        .any(|request| request.starts_with("POST /developer/keys.php")));
    for request in &requests {
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer stored-access-token"),
            "the original sends the access code of the account: {request}"
        );
    }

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
fn serves_the_page_of_the_data_of_the_developers() {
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

    let service = MockOrigin::start(vec![
        MockAnswer::bytes(
            "GET",
            "/data/index.php",
            200,
            "text/html",
            b"<html>streams</html>",
        ),
        MockAnswer::bytes(
            "GET",
            "/data/users.php",
            200,
            "text/html",
            b"<html>users</html>",
        ),
    ]);
    server.set_developer_origins(None, Some(format!("http://{}/data/", service.address)));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/data?page=users",
        &[
            ("X-EFBX-Access", &token),
            ("Referer", &format!("http://{}/monitor/", server.local_addr)),
            ("X-efbX-Dev-Data", "1"),
            ("Origin", &format!("http://{}", server.local_addr)),
        ],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(response.body, b"<html>users</html>");

    // The original refuses the page that it does not know.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/data?page=other",
        &[
            ("X-EFBX-Access", &token),
            ("Referer", &format!("http://{}/monitor/", server.local_addr)),
            ("X-efbX-Dev-Data", "1"),
        ],
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.body, b"Unknown page.");

    // The original serves the page only to the application of the data of the
    // developers on the machine of the pilot.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/data",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 403);
    assert_eq!(response.body, b"Open Dev Data inside efbX on this PC.");

    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /data/users.php"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn relays_the_actions_of_the_developers() {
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

    let service = MockOrigin::start(vec![
        MockAnswer::json(
            "POST",
            "/billing/admin-action-paddle.php",
            200,
            r#"{"success":true}"#,
        ),
        MockAnswer::json(
            "POST",
            "/developer/admin-approval.php",
            200,
            r#"{"success":true}"#,
        ),
    ]);
    server.set_developer_origins(Some(format!("http://{}/developer/", service.address)), None);
    server.set_billing_api_origin(Some(format!("http://{}/billing/", service.address)));

    for route in ["/efbx/admin/billing-action", "/efbx/admin/developer-action"] {
        let response = http_post(
            server.local_addr,
            route,
            &[
                ("X-EFBX-Access", &token),
                ("Referer", &format!("http://{}/monitor/", server.local_addr)),
                ("X-efbX-Dev-Data", "1"),
            ],
            br#"{"action":"approve"}"#,
        );
        assert_eq!(response.status, 200, "the route {route} is relayed");
    }

    // The original refuses the action of a request that comes from another
    // place.
    let response = http_post(
        server.local_addr,
        "/efbx/admin/billing-action",
        &[("X-EFBX-Access", &token)],
        br#"{"action":"approve"}"#,
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("local_dev_app_required"));

    let requests = service.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests
        .iter()
        .any(|request| request.starts_with("POST /billing/admin-action-paddle.php")));
    assert!(requests
        .iter()
        .any(|request| request.starts_with("POST /developer/admin-approval.php")));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn shuts_the_application_down() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/shutdown",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["message"], serde_json::json!("efbX is shutting down."));

    server.shutdown();
}

#[test]
fn refuses_the_catalogue_of_the_application_store_without_a_session() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/apps/catalogue",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 401);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("Not signed in"));

    server.shutdown();
}

#[test]
fn publishes_the_summary_of_the_billing_account() {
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

    let backend = MockBackend::start(vec![(
        "GET /billing/summary-paddle.php".to_owned(),
        r#"{"success":true,"status":"active"}"#.to_owned(),
    )]);
    server.set_cloud_endpoints(
        None,
        Some(format!(
            "http://{}/billing/summary-paddle.php",
            backend.address
        )),
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/billing/summary",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid summary JSON");
    assert_eq!(body["status"], serde_json::json!("active"));

    // The original caches the answer of the backend in the settings of the
    // account.
    let settings: serde_json::Value = serde_json::from_slice(
        &fs::read(app_data.join("Settings.json")).expect("read the settings"),
    )
    .expect("valid settings JSON");
    assert_eq!(
        settings["root"]["billing"]["status"],
        serde_json::json!("active")
    );

    server.shutdown();
}

#[test]
fn refuses_the_summary_of_the_billing_account_without_a_session() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(app_data.join("Settings.json"), br#"{"root":{}}"#).expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/billing/summary",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("Not signed in"));

    server.shutdown();
}

#[test]
fn publishes_the_state_of_the_background() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"loggedInUserID":"12345"},"12345":{"index":{"backgroundImg":"/img/bgs/wizz.jpg","backgroundSyncAirline":"true"}}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/backgrounds/state",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid state JSON");
    assert_eq!(body["type"], serde_json::json!("background_state"));
    assert_eq!(body["userId"], serde_json::json!("12345"));
    assert_eq!(body["manual"], serde_json::json!("/img/bgs/wizz.jpg"));
    assert_eq!(body["preset"], serde_json::json!("wizz"));
    assert_eq!(body["revision"], serde_json::json!(1));
    assert!(body["epoch"].as_str().is_some());

    server.shutdown();
}

#[test]
fn opens_the_stream_of_the_settings() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let mut stream = open_stream(
        server.local_addr,
        "/efbx/settings/events",
        &[("X-EFBX-Access", &token)],
    );
    let mut events = String::new();
    read_stream_until(&mut stream, &mut events, "background_state");
    assert!(events.contains("200 OK"), "{events}");
    assert!(events.contains("text/event-stream"), "{events}");
    assert!(events.contains("settings_stream_connected"), "{events}");
    assert!(events.contains("settings_json_changed"), "{events}");
    assert!(events.contains("background_state"), "{events}");

    // The connector keeps the stream open, so the client closes it before the
    // server shuts down.
    drop(stream);
    server.shutdown();
}

#[test]
fn publishes_the_changed_settings_to_the_stream() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let mut stream = open_stream(
        server.local_addr,
        "/efbx/settings/events",
        &[("X-EFBX-Access", &token)],
    );
    let mut events = String::new();
    read_stream_until(&mut stream, &mut events, "background_state");

    // The original watches the settings file and publishes the changed
    // settings to the connected clients.
    let response = http_post(
        server.local_addr,
        "/efbx/settings/store",
        &[("X-EFBX-Access", &token)],
        br#"{"root":{"loggedInUserID":"12345"},"marker":"changed-settings"}"#,
    );
    assert_eq!(response.status, 200);

    read_stream_until(&mut stream, &mut events, "changed-settings");
    assert!(events.contains("settings_json_changed"), "{events}");
    assert!(events.contains("changed-settings"), "{events}");

    drop(stream);
    server.shutdown();
}

#[test]
fn prepares_the_background_preset_of_the_account() {
    let frontend = TestFrontend::create();
    fs::create_dir_all(frontend.root.join("img").join("bgs"))
        .expect("create the background preset directory");
    fs::write(
        frontend.root.join("img").join("bgs").join("wizz.jpg"),
        [0xFF, 0xD8, 0xFF, 0x00],
    )
    .expect("write the background preset");
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"loggedInUserID":"12345"},"12345":{"index":{"backgroundImg":"/img/bgs/wizz.jpg"}}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/backgrounds/state",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid state JSON");
    assert_eq!(body["preset"], serde_json::json!("wizz"));
    assert_eq!(body["revision"], serde_json::json!(1));
    assert_eq!(body["ready"], serde_json::json!(false));

    // The original prepares the preset in the background.
    let mut ready = false;
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(20));
        let response = http_request(
            server.local_addr,
            "GET",
            "/efbx/backgrounds/state",
            &[("X-EFBX-Access", &token)],
        );
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid state JSON");
        if body["ready"] == serde_json::json!(true) {
            ready = true;
            break;
        }
    }
    assert!(ready, "the background preset was not prepared");

    server.shutdown();
}

#[test]
fn serves_the_logbook_of_the_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let flights = app_data.join("Flights");
    fs::create_dir_all(&flights).expect("create the flights directory");
    fs::write(
        flights.join("logbook.json"),
        br#"[{"id":"1","date":"2024-05-04","flightNo":"DLH400","aircraftType":"A320","registration":"D-AIZA","departure":"EDDF","arrival":"EDDM","outLatLon":[50.03,8.57],"inLatLon":[48.35,11.79],"outZ":"32000","inZ":"24000","totalTime":1.5,"night":0.0,"role":"Captain","engine":"CFM56","captain":"Tester","otherCrew":"Other","remarks":"","notes":"trackedFlightId:1","landingEvents":[],"routePolyline":"","routeAltFt":[],"repairGapIndices":[]}]"#,
    )
    .expect("write the logbook file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(
        response.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    let revision = response
        .header("x-efbx-logbook-revision")
        .expect("the revision of the logbook")
        .to_owned();
    assert_eq!(revision.len(), 32);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid logbook JSON");
    let entries = body.as_array().expect("the entries of the logbook");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["id"], serde_json::json!("1"));
    assert_eq!(entries[0]["flightNo"], serde_json::json!("DLH400"));
    assert_eq!(entries[0]["departure"], serde_json::json!("EDDF"));
    assert_eq!(entries[0]["outLatLon"][0], serde_json::json!(50.03));
    assert_eq!(entries[0]["landings"], serde_json::json!(0));

    // The original answers the revision of the logbook on its own route.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook/revision",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid revision JSON");
    assert_eq!(body["revision"], serde_json::json!(revision));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn changes_and_deletes_a_flight_of_the_logbook() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let flights = app_data.join("Flights");
    fs::create_dir_all(&flights).expect("create the flights directory");
    fs::write(
        flights.join("logbook.json"),
        br#"[{"id":"1","date":"2024-05-04","flightNo":"DLH400","aircraftType":"A320","registration":"D-AIZA","departure":"EDDF","arrival":"EDDM","landings":0,"role":"Captain","remarks":""}]"#,
    )
    .expect("write the logbook file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/flights/updatelogbook",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"1","flightNo":"DLH401","remarks":"smooth landing"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid logbook JSON");
    let entries = body.as_array().expect("the entries of the logbook");
    assert_eq!(entries[0]["flightNo"], serde_json::json!("DLH401"));
    assert_eq!(entries[0]["remarks"], serde_json::json!("smooth landing"));

    // The original keeps the previous content of the file in a rolling
    // backup.
    assert!(flights
        .join("Backups")
        .join("logbook_last_good.json")
        .is_file());

    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/delete",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"1"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["deleted"], serde_json::json!(true));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid logbook JSON");
    assert!(body
        .as_array()
        .expect("the entries of the logbook")
        .is_empty());

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_invalid_requests_of_the_logbook() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/delete",
        &[("X-EFBX-Access", &token)],
        br#"{}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("Missing id."));

    let response = http_post(
        server.local_addr,
        "/efbx/flights/updatelogbook",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"1"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("No update fields supplied.")
    );

    let response = http_post(
        server.local_addr,
        "/efbx/flights/updatelogbook",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"1","location":"elsewhere","flightNo":"DLH401"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("location must be 'current' or 'logbook'.")
    );

    let response = http_post(
        server.local_addr,
        "/efbx/flights/updatelogbook",
        &[("X-EFBX-Access", &token)],
        br#"{"location":"current","flightNo":"DLH401"}"#,
    );
    assert_eq!(response.status, 404);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Current flight not found.")
    );

    let response = http_post(
        server.local_addr,
        "/efbx/flights/updatelogbook",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"404","flightNo":"DLH401"}"#,
    );
    assert_eq!(response.status, 404);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("Logbook entry not found."));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn reports_the_progress_of_the_logbook_import() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook/import/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid progress JSON");
    assert_eq!(body["source"], serde_json::json!("Volanta"));
    assert_eq!(body["stage"], serde_json::json!("Idle"));
    assert_eq!(body["active"], serde_json::json!(false));
    assert_eq!(body["completed"], serde_json::json!(false));
    assert_eq!(body["percent"], serde_json::json!(0));
    assert!(body["updatedUtc"].as_str().unwrap().ends_with('Z'));

    server.shutdown();
}

/// Builds a synthetic export of Volanta with two flights.
fn volanta_export_zip() -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for index in 0..2 {
        writer
            .start_file(format!("flights/flight-{index:04}.json"), options)
            .expect("start the flight of the export");
        let flight = volanta_flight(index);
        writer
            .write_all(flight.to_string().as_bytes())
            .expect("write the flight of the export");
    }
    writer
        .finish()
        .expect("finish the export of Volanta")
        .into_inner()
}

/// A synthetic flight of the export of Volanta.
fn volanta_flight(index: usize) -> serde_json::Value {
    let pushback = 8 * 60 + index as i64 * 240;
    serde_json::json!({
        "id": format!("volanta-flight-{index:04}"),
        "state": "Completed",
        "pushbackTime": volanta_clock(pushback),
        "gateArrivalTime": volanta_clock(pushback + 110),
        "effectiveBlockTime": 6600,
        "note": "Synthetic flight",
        "from": { "icao": "EDDF", "latitude": 50.0333, "longitude": 8.5706 },
        "target": { "icao": "EDDM", "latitude": 48.3538, "longitude": 11.7861 },
        "aircraft": { "icao": "A320", "registration": "D-AIZA", "call": "DLH400" },
        "trackPoints": volanta_track_points(pushback),
    })
}

/// The points of the route of a synthetic flight of the export of Volanta.
fn volanta_track_points(pushback: i64) -> Vec<serde_json::Value> {
    (0..12)
        .map(|step| {
            let ratio = step as f64 / 11.0;
            serde_json::json!({
                "latitude": 50.0333 + (48.3538 - 50.0333) * ratio,
                "longitude": 8.5706 + (11.7861 - 8.5706) * ratio,
                "time": volanta_clock(pushback + step as i64 * 10),
                "altitude": 1000 + step * 2000,
                "groundSpeed": 280,
            })
        })
        .collect()
}

/// The moment of a synthetic flight of the export of Volanta.
fn volanta_clock(minutes: i64) -> String {
    format!("2024-05-04T{:02}:{:02}:00Z", minutes / 60, minutes % 60)
}

/// The mapping of the fields of the import of the export of Volanta.
fn volanta_mapping() -> String {
    let mapping = serde_json::json!({
        "sourceId": "id",
        "status": "state",
        "departure": "from/icao",
        "arrival": "target/icao",
        "outTime": "pushbackTime",
        "inTime": "gateArrivalTime",
        "blockDuration": "effectiveBlockTime",
        "blockDurationUnit": "seconds",
        "flightNo": "aircraft/call",
        "aircraftType": "aircraft/icao",
        "registration": "aircraft/registration",
        "remarks": "note",
        "routeArray": "trackPoints",
        "latitude": "latitude",
        "longitude": "longitude",
        "sampleTime": "time",
        "altitude": "altitude",
        "altitudeUnit": "feet",
        "groundSpeed": "groundSpeed",
        "groundSpeedUnit": "knots",
        "overwriteExistingVolantaImports": false,
    });
    BASE64.encode(mapping.to_string().as_bytes())
}

#[test]
fn analyses_the_export_of_volanta() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/import/volanta/analyze",
        &[("X-EFBX-Access", &token)],
        &volanta_export_zip(),
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid analysis JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["totalFlights"], serde_json::json!(2));
    assert_eq!(body["sampledFlights"], serde_json::json!(2));

    // The original suggests the fields of the flights of the archive.
    let suggested = &body["suggested"];
    assert_eq!(suggested["sourceId"], serde_json::json!("id"));
    assert_eq!(suggested["status"], serde_json::json!("state"));
    assert_eq!(suggested["departure"], serde_json::json!("from/icao"));
    assert_eq!(suggested["arrival"], serde_json::json!("target/icao"));
    assert_eq!(suggested["outTime"], serde_json::json!("pushbackTime"));
    assert_eq!(suggested["inTime"], serde_json::json!("gateArrivalTime"));
    assert_eq!(
        suggested["blockDuration"],
        serde_json::json!("effectiveBlockTime")
    );
    assert_eq!(suggested["flightNo"], serde_json::json!("aircraft/call"));
    assert_eq!(
        suggested["aircraftType"],
        serde_json::json!("aircraft/icao")
    );
    assert_eq!(
        suggested["registration"],
        serde_json::json!("aircraft/registration")
    );
    assert_eq!(suggested["remarks"], serde_json::json!("note"));
    assert_eq!(suggested["routeArray"], serde_json::json!("trackPoints"));
    assert_eq!(suggested["latitude"], serde_json::json!("latitude"));
    assert_eq!(suggested["longitude"], serde_json::json!("longitude"));
    assert_eq!(suggested["sampleTime"], serde_json::json!("time"));
    assert_eq!(suggested["altitude"], serde_json::json!("altitude"));
    assert_eq!(suggested["groundSpeed"], serde_json::json!("groundSpeed"));

    // The original names the units of the values of the archive.
    assert_eq!(
        body["suggestedUnits"]["blockDurationUnit"],
        serde_json::json!("seconds")
    );
    assert_eq!(
        body["suggestedUnits"]["altitudeUnit"],
        serde_json::json!("feet")
    );
    assert_eq!(
        body["suggestedUnits"]["groundSpeedUnit"],
        serde_json::json!("knots")
    );

    // The original shows one flight of the archive with its values.
    let example = &body["exampleFlight"];
    assert_eq!(
        example["flightId"],
        serde_json::json!("volanta-flight-0001")
    );
    assert_eq!(example["routeArrayPath"], serde_json::json!("trackPoints"));
    assert_eq!(example["latitudePath"], serde_json::json!("latitude"));
    assert_eq!(example["longitudePath"], serde_json::json!("longitude"));
    assert_eq!(
        example["routePoints"].as_array().map(Vec::len),
        Some(12),
        "the points of the route of the example"
    );
    assert_eq!(example["fields"]["state"], serde_json::json!("Completed"));

    server.shutdown();
}

#[test]
fn imports_the_logbook_of_volanta() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let mapping = volanta_mapping();
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/import/volanta",
        &[
            ("X-EFBX-Access", &token),
            ("X-Import-Job-Id", "job-volanta-1"),
            ("X-Volanta-Mapping", &mapping),
        ],
        &volanta_export_zip(),
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid import JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["source"], serde_json::json!("Volanta"));
    assert_eq!(body["totalFlights"], serde_json::json!(2));
    assert_eq!(body["imported"], serde_json::json!(2));
    assert_eq!(body["skipped"], serde_json::json!(0));
    assert_eq!(body["duplicates"], serde_json::json!(0));
    assert_eq!(body["removedExistingVolanta"], serde_json::json!(0));
    assert_eq!(body["errors"], serde_json::json!([]));

    // The original writes the flights of the archive into the logbook.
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
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["id"], serde_json::json!("00000000001"));
    assert_eq!(entries[0]["date"], serde_json::json!("2024-05-04"));
    assert_eq!(entries[0]["departure"], serde_json::json!("EDDF"));
    assert_eq!(entries[0]["arrival"], serde_json::json!("EDDM"));
    assert_eq!(entries[0]["outZ"], serde_json::json!("08:00"));
    assert_eq!(entries[0]["inZ"], serde_json::json!("09:50"));
    assert_eq!(entries[0]["flightNo"], serde_json::json!("DLH400"));
    assert_eq!(entries[0]["aircraftType"], serde_json::json!("A320"));
    assert_eq!(entries[0]["registration"], serde_json::json!("D-AIZA"));
    assert_eq!(entries[0]["totalTime"], serde_json::json!(1.83));
    assert_eq!(entries[0]["role"], serde_json::json!("PIC"));
    assert_eq!(
        entries[0]["remarks"],
        serde_json::json!("Volanta Import; Synthetic flight")
    );
    assert_eq!(
        entries[0]["notes"],
        serde_json::json!("volantaFlightId:volanta-flight-0000")
    );
    assert!(!entries[0]["routePolyline"]
        .as_str()
        .expect("the route of the flight")
        .is_empty());
    assert_eq!(
        entries[0]["routeAltFt"].as_array().map(Vec::len),
        Some(12),
        "the altitudes of the route of the flight"
    );
    assert_eq!(entries[1]["id"], serde_json::json!("00000000002"));
    assert_eq!(entries[1]["outZ"], serde_json::json!("12:00"));
    assert_eq!(entries[1]["inZ"], serde_json::json!("13:50"));

    // The original keeps a copy of the logbook before the import.
    let backups = app_data.join("Flights").join("Backups");
    assert!(
        backups
            .read_dir()
            .expect("read the backups of the logbook")
            .filter_map(Result::ok)
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with("logbook-before-volanta-import-")),
        "the backup of the logbook before the import"
    );

    // The original reports the progress of the import.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook/import/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid progress JSON");
    assert_eq!(body["jobId"], serde_json::json!("job-volanta-1"));
    assert_eq!(body["source"], serde_json::json!("Volanta"));
    assert_eq!(body["active"], serde_json::json!(false));
    assert_eq!(body["completed"], serde_json::json!(true));
    assert_eq!(body["stage"], serde_json::json!("Import complete"));
    assert_eq!(body["percent"], serde_json::json!(100));
    assert_eq!(body["processed"], serde_json::json!(2));
    assert_eq!(body["imported"], serde_json::json!(2));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_invalid_exports_of_volanta() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original refuses an archive that is not a zip file.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/import/volanta/analyze",
        &[("X-EFBX-Access", &token)],
        b"this is not an archive",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("volanta_upload_must_be_zip")
    );

    // The original refuses an empty body.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/import/volanta",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("empty_upload"));

    // The original refuses a body that is not a zip file.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/import/volanta",
        &[("X-EFBX-Access", &token)],
        b"this is not an archive",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("volanta_upload_must_be_zip")
    );

    // The original refuses a mapping that it cannot read.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/import/volanta",
        &[
            ("X-EFBX-Access", &token),
            ("X-Volanta-Mapping", "not base64 at all"),
        ],
        &volanta_export_zip(),
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_volanta_mapping"));

    // The original refuses an archive without flights.
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("readme.txt", SimpleFileOptions::default())
        .expect("start the file of the archive");
    writer
        .write_all(b"nothing to import")
        .expect("write the file");
    let archive = writer.finish().expect("finish the archive").into_inner();
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/import/volanta/analyze",
        &[("X-EFBX-Access", &token)],
        &archive,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("no_volanta_flights_found"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn reads_the_export_of_volanta_from_a_multipart_form() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let archive = volanta_export_zip();
    let mut body = Vec::new();
    body.extend_from_slice(b"--openefb-volanta\r\n");
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"volanta-export.zip\"\r\n",
    );
    body.extend_from_slice(b"Content-Type: application/zip\r\n\r\n");
    body.extend_from_slice(&archive);
    body.extend_from_slice(b"\r\n--openefb-volanta--\r\n");

    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/import/volanta/analyze",
        &[
            ("X-EFBX-Access", &token),
            (
                "Content-Type",
                "multipart/form-data; boundary=openefb-volanta",
            ),
        ],
        &body,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid analysis JSON");
    assert_eq!(body["totalFlights"], serde_json::json!(2));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn serves_the_tree_of_the_manuals() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let manuals = app_data.join("Manuals");
    fs::create_dir_all(manuals.join("Aircraft")).expect("create the manuals folder");
    let document = b"%PDF-1.4 test";
    fs::write(manuals.join("Aircraft").join("A320.pdf"), document).expect("write the manual");
    fs::write(manuals.join("notes.html"), b"<html>notes</html>").expect("write the manual");
    fs::write(manuals.join("ignored.txt"), b"ignored").expect("write the ignored file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/manuals/get",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid tree JSON");
    let entries = body.as_array().expect("the children of the manuals");
    assert_eq!(entries.len(), 2);

    // The original puts the folders before the documents.
    assert_eq!(entries[0]["type"], serde_json::json!("folder"));
    assert_eq!(entries[0]["title"], serde_json::json!("Aircraft"));
    assert_eq!(entries[0]["relativePath"], serde_json::json!("Aircraft"));
    assert_eq!(entries[0]["id"], serde_json::json!("folder-aircraft"));
    let children = entries[0]["children"]
        .as_array()
        .expect("the children of the folder");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0]["type"], serde_json::json!("pdf"));
    assert_eq!(children[0]["title"], serde_json::json!("A320"));
    assert_eq!(children[0]["fileName"], serde_json::json!("A320.pdf"));
    assert_eq!(
        children[0]["relativePath"],
        serde_json::json!("Aircraft/A320.pdf")
    );
    assert_eq!(
        children[0]["url"],
        serde_json::json!("/efbx/manuals/render?path=Aircraft%2FA320.pdf")
    );
    assert_eq!(
        children[0]["sizeBytes"],
        serde_json::json!(document.len() as u64)
    );
    assert!(children[0]["lastModifiedUtc"]
        .as_str()
        .expect("the moment of the change")
        .ends_with('Z'));

    // The documents of the root come after the folders.
    assert_eq!(entries[1]["type"], serde_json::json!("html"));
    assert_eq!(entries[1]["title"], serde_json::json!("notes"));
    assert_eq!(entries[1]["relativePath"], serde_json::json!("notes.html"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn renders_a_manual_of_the_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let manuals = app_data.join("Manuals");
    fs::create_dir_all(manuals.join("Aircraft")).expect("create the manuals folder");
    let document = b"%PDF-1.4 test";
    fs::write(manuals.join("Aircraft").join("A320.pdf"), document).expect("write the manual");
    fs::write(manuals.join("notes.html"), b"<html>notes</html>").expect("write the manual");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/manuals/render?path=Aircraft%2FA320.pdf",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/pdf"));
    assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(response.body, document);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/manuals/render?path=notes.html",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert!(response
        .header("content-security-policy")
        .expect("the policy of the document")
        .starts_with("sandbox allow-scripts;"));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/manuals/render",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing 'path' parameter."
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/manuals/render?path=..%2F..%2FWindows%2Fwin.ini",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 403);
    assert_eq!(String::from_utf8_lossy(&response.body), "Forbidden path.");

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/manuals/render?path=missing.pdf",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 404);
    assert_eq!(String::from_utf8_lossy(&response.body), "Manual not found.");

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn uploads_a_manual_of_the_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let manuals = app_data.join("Manuals");
    fs::create_dir_all(&manuals).expect("create the manuals folder");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let payload = serde_json::json!({
        "folderPath": "Aircraft",
        "fileName": "A320.pdf",
        "fileBase64": BASE64.encode(b"%PDF-1.4 uploaded"),
    })
    .to_string();
    let response = http_post(
        server.local_addr,
        "/efbx/manuals/upload",
        &[("X-EFBX-Access", &token)],
        payload.as_bytes(),
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["ok"], serde_json::json!(true));
    assert_eq!(
        body["message"],
        serde_json::json!("Manual uploaded successfully.")
    );
    assert_eq!(body["savedPath"], serde_json::json!("Aircraft/A320.pdf"));
    assert!(manuals.join("Aircraft").join("A320.pdf").is_file());

    // The original keeps the document that carries the same name and gives
    // the new document another name.
    let response = http_post(
        server.local_addr,
        "/efbx/manuals/upload",
        &[("X-EFBX-Access", &token)],
        payload.as_bytes(),
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["savedPath"],
        serde_json::json!("Aircraft/A320 (2).pdf")
    );
    assert!(manuals.join("Aircraft").join("A320 (2).pdf").is_file());

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn changes_the_manuals_of_the_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let manuals = app_data.join("Manuals");
    fs::create_dir_all(&manuals).expect("create the manuals folder");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/createfolder",
        &[("X-EFBX-Access", &token)],
        br#"{"parentFolderPath":"","folderName":"Aircraft"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["ok"], serde_json::json!(true));
    assert_eq!(
        body["message"],
        serde_json::json!("Folder created successfully.")
    );
    assert_eq!(body["createdPath"], serde_json::json!("Aircraft"));
    assert!(manuals.join("Aircraft").is_dir());

    let payload = serde_json::json!({
        "folderPath": "Aircraft",
        "fileName": "A320.pdf",
        "fileBase64": BASE64.encode(b"%PDF-1.4 uploaded"),
    })
    .to_string();
    let response = http_post(
        server.local_addr,
        "/efbx/manuals/upload",
        &[("X-EFBX-Access", &token)],
        payload.as_bytes(),
    );
    assert_eq!(response.status, 200);

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/rename",
        &[("X-EFBX-Access", &token)],
        br#"{"itemType":"folder","relativePath":"Aircraft","newName":"Fleet"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["ok"], serde_json::json!(true));
    assert!(manuals.join("Fleet").is_dir());
    assert!(!manuals.join("Aircraft").exists());

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/move",
        &[("X-EFBX-Access", &token)],
        br#"{"itemType":"pdf","relativePath":"Fleet/A320.pdf","targetFolderPath":""}"#,
    );
    assert_eq!(response.status, 200);
    assert!(manuals.join("A320.pdf").is_file());
    assert!(!manuals.join("Fleet").join("A320.pdf").exists());

    // The original keeps the extension of the document when the new name
    // carries none.
    let response = http_post(
        server.local_addr,
        "/efbx/manuals/rename",
        &[("X-EFBX-Access", &token)],
        br#"{"itemType":"pdf","relativePath":"A320.pdf","newName":"A321"}"#,
    );
    assert_eq!(response.status, 200);
    assert!(manuals.join("A321.pdf").is_file());

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/delete",
        &[("X-EFBX-Access", &token)],
        br#"{"itemType":"pdf","relativePath":"A321.pdf"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["ok"], serde_json::json!(true));
    assert!(!manuals.join("A321.pdf").exists());

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/delete",
        &[("X-EFBX-Access", &token)],
        br#"{"itemType":"folder","relativePath":"Fleet"}"#,
    );
    assert_eq!(response.status, 200);
    assert!(!manuals.join("Fleet").exists());

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_invalid_requests_of_the_manuals() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/upload",
        &[("X-EFBX-Access", &token)],
        br#"{"folderPath":"","fileName":"","fileBase64":"JVBERi0="}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing file name."
    );

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/upload",
        &[("X-EFBX-Access", &token)],
        br#"{"folderPath":"","fileName":"notes.txt","fileBase64":"JVBERi0="}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Only PDF and HTML files are allowed."
    );

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/upload",
        &[("X-EFBX-Access", &token)],
        br#"{"folderPath":"","fileName":"notes.pdf","fileBase64":"not base64"}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Invalid file data."
    );

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/upload",
        &[("X-EFBX-Access", &token)],
        br#"{"folderPath":"","fileName":"notes.pdf","fileBase64":"bm90IGEgcGRm"}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Uploaded file is not a valid PDF."
    );

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/createfolder",
        &[("X-EFBX-Access", &token)],
        br#"{"parentFolderPath":"missing","folderName":"Aircraft"}"#,
    );
    assert_eq!(response.status, 404);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Parent folder does not exist."
    );

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/createfolder",
        &[("X-EFBX-Access", &token)],
        br#"{"parentFolderPath":"","folderName":""}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Folder name is required."
    );

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/rename",
        &[("X-EFBX-Access", &token)],
        br#"{"itemType":"folder","relativePath":"","newName":"Aircraft"}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing path or new name."
    );

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/rename",
        &[("X-EFBX-Access", &token)],
        br#"{"itemType":"word","relativePath":"notes.txt","newName":"other.txt"}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Invalid item type."
    );

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/delete",
        &[("X-EFBX-Access", &token)],
        br#"{"itemType":"pdf","relativePath":""}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing item path."
    );

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/delete",
        &[("X-EFBX-Access", &token)],
        br#"{"itemType":"pdf","relativePath":"missing.pdf"}"#,
    );
    assert_eq!(response.status, 404);
    assert_eq!(String::from_utf8_lossy(&response.body), "File not found.");

    let response = http_post(
        server.local_addr,
        "/efbx/manuals/move",
        &[("X-EFBX-Access", &token)],
        br#"{"itemType":"folder","relativePath":"Aircraft","targetFolderPath":""}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing source path or invalid document type."
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn accepts_the_messages_of_the_vpilot_plugin() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The plugin posts from the same PC as the connector, without a token.
    let response = http_post(
        server.local_addr,
        "/efbx/vpilot/message",
        &[],
        br#"{"kind":"radio","from":"vPilot","message":"EDDF 12 o'clock","callsign":"DLH400"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid bridge JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["ok"], serde_json::json!(true));
    assert_eq!(body["id"], serde_json::json!(1));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/vpilot/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid status JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["mode"], serde_json::json!("vpilot-plugin-bridge"));
    assert_eq!(
        body["postEndpoint"],
        serde_json::json!("/efbx/vpilot/message")
    );
    assert_eq!(
        body["messagesEndpoint"],
        serde_json::json!("/efbx/vpilot/messages")
    );
    assert_eq!(
        body["eventsEndpoint"],
        serde_json::json!("/efbx/vpilot/events")
    );
    assert_eq!(body["bridgeSeen"], serde_json::json!(true));
    assert_eq!(body["lastCallsign"], serde_json::json!("DLH400"));
    assert_eq!(body["lastKind"], serde_json::json!("radio"));
    assert_eq!(body["messageCount"], serde_json::json!(1));
    assert!(body["lastMessageUtc"].as_str().unwrap().ends_with('Z'));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/vpilot/messages?since=0&limit=10",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid messages JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["bridgeSeen"], serde_json::json!(true));
    let messages = body["messages"].as_array().expect("the messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["id"], serde_json::json!(1));
    assert_eq!(messages[0]["kind"], serde_json::json!("radio"));
    assert_eq!(messages[0]["from"], serde_json::json!("vPilot"));
    assert_eq!(messages[0]["message"], serde_json::json!("EDDF 12 o'clock"));
    assert_eq!(messages[0]["callsign"], serde_json::json!("DLH400"));
    assert!(messages[0]["receivedUtc"].as_str().unwrap().ends_with('Z'));

    server.shutdown();
}

#[test]
fn refuses_the_malformed_messages_of_the_vpilot_plugin() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(server.local_addr, "/efbx/vpilot/message", &[], b"   ");
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid bridge JSON");
    assert_eq!(body["error"], serde_json::json!("empty_body"));

    let response = http_post(server.local_addr, "/efbx/vpilot/message", &[], b"not json");
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid bridge JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_json"));

    let response = http_post(
        server.local_addr,
        "/efbx/vpilot/message",
        &[],
        br#"{"kind":"radio"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid bridge JSON");
    assert_eq!(body["error"], serde_json::json!("missing_message"));

    // The original only counts the messages that it accepted.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/vpilot/status",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid status JSON");
    assert_eq!(body["bridgeSeen"], serde_json::json!(false));
    assert_eq!(body["messageCount"], serde_json::json!(0));

    server.shutdown();
}

#[test]
fn publishes_the_messages_of_the_vpilot_plugin_to_the_stream() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let mut stream = open_stream(
        server.local_addr,
        "/efbx/vpilot/events",
        &[("X-EFBX-Access", &token)],
    );
    let mut events = String::new();
    read_stream_until(&mut stream, &mut events, "vpilot_bridge_stream_connected");
    assert!(events.contains("200 OK"), "{events}");
    assert!(events.contains("text/event-stream"), "{events}");

    let response = http_post(
        server.local_addr,
        "/efbx/vpilot/message",
        &[],
        br#"{"message":"line up and wait"}"#,
    );
    assert_eq!(response.status, 200);

    read_stream_until(&mut stream, &mut events, "vpilot_bridge_message");
    assert!(events.contains("line up and wait"), "{events}");

    drop(stream);
    server.shutdown();
}

#[test]
fn refuses_the_install_without_the_application() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original refuses a request that does not name the folder of the
    // application and the identifier of its package.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/install",
        &[("X-EFBX-Access", &token)],
        br#"{"folderName":"eBrief"}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing or invalid folderName or repoId"
    );

    let response = http_post(
        server.local_addr,
        "/efbx/apps/install",
        &[("X-EFBX-Access", &token)],
        b"not json",
    );
    assert_eq!(response.status, 500);
    assert!(String::from_utf8_lossy(&response.body).starts_with("Install failed to start:"));

    server.shutdown();
}

#[test]
fn refuses_the_retired_route_manual_lite() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original retired the RouteManual Lite and refuses its install.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/install",
        &[("X-EFBX-Access", &token)],
        br#"{"folderName":"routemanuallite","repoId":"RMLITE"}"#,
    );
    assert_eq!(response.status, 410);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("routemanual_lite_retired"));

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

#[test]
fn starts_the_installation_of_an_application() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    server.set_app_stream(Some("public".to_owned()));
    // The test does not reach the repository of efbX, so it disables it.
    server.set_app_repository_origin(None);
    server.set_app_records_origin(None);
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original answers the request before the installation runs.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/install",
        &[("X-EFBX-Access", &token)],
        br#"{"folderName":"eBrief","repoId":"EBRIEF"}"#,
    );
    assert_eq!(response.status, 202);
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_eq!(response.body, br#"{"started":true}"#);

    // The port cannot download the package of the repository, because the
    // test disables the repository, so the installation fails at the download
    // and the status route names the reason of the failure.
    let mut status = None;
    for _ in 0..300 {
        let response = http_request(
            server.local_addr,
            "GET",
            "/efbx/apps/install/status",
            &[("X-EFBX-Access", &token)],
        );
        assert_eq!(response.status, 200);
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid status JSON");
        if body["Stage"] == serde_json::json!("Failed") {
            status = Some(body);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let body = status.expect("the installation failed");
    assert_eq!(body["Active"], serde_json::json!(false));
    assert_eq!(body["FolderName"], serde_json::json!("eBrief"));
    assert_eq!(body["RepoId"], serde_json::json!("EBRIEF"));
    assert_eq!(body["Percent"], serde_json::json!(10));
    assert_eq!(body["Succeeded"], serde_json::json!(false));
    assert!(body["Error"]
        .as_str()
        .expect("the error of the installation")
        .contains("cannot be downloaded"));

    server.shutdown();
}

#[test]
fn refuses_the_uninstall_without_a_session() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original needs the access token of the account, because it writes
    // the record of the uninstall to the backend of efbX.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/uninstall",
        &[("X-EFBX-Access", &token)],
        br#"{"folderName":"eBrief","repoId":"EBRIEF"}"#,
    );
    assert_eq!(response.status, 401);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "No authenticated efbX access token is available"
    );

    // The original refuses a request that does not name the application
    // before it looks for the access token.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/uninstall",
        &[("X-EFBX-Access", &token)],
        br#"{"repoId":"EBRIEF"}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing or invalid folderName or repoId"
    );

    server.shutdown();
}

#[test]
fn removes_an_application_and_names_the_missing_cloud_record() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    assert!(frontend.root.join("eBrief").is_dir());

    // The original removes the folder of the application, drops its archive
    // and writes the record of the uninstall to the backend of efbX. The port
    // removes the folder and names the failure of the record, because the
    // test disables the backend.
    server.set_app_records_origin(None);
    let response = http_post(
        server.local_addr,
        "/efbx/apps/uninstall",
        &[("X-EFBX-Access", &token)],
        br#"{"folderName":"eBrief","repoId":"EBRIEF"}"#,
    );
    assert_eq!(response.status, 500);
    assert_eq!(response.header("content-type"), Some("text/plain"));
    let message = String::from_utf8_lossy(&response.body);
    assert!(message.starts_with("Uninstall failed:"));
    assert!(message.contains("is not configured"));
    assert!(!frontend.root.join("eBrief").exists());

    server.shutdown();
}

#[test]
fn reads_the_stream_of_the_installation() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original refuses the request without the identifier of the account.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/installstream",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("missing_userID"));

    // The port cannot read the stream of the installation, because the test
    // disables the service of efbX.
    server.set_app_records_origin(None);
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/installstream?userID=12345",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 500);
    assert_eq!(
        response.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(response.header("pragma"), Some("no-cache"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("install_stream_get_failed")
    );

    server.shutdown();
}

#[test]
fn writes_the_stream_of_the_installation() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original refuses a request without the identifier of the account and
    // the name of the stream.
    let response = http_post(
        server.local_addr,
        "/efbx/admin/installstream",
        &[("X-EFBX-Access", &token)],
        br#"{"userID":"12345"}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing or invalid userID or stream"
    );

    // The original accepts the letters, the digits, the underline and the
    // dash of a name of at most 32 characters.
    let response = http_post(
        server.local_addr,
        "/efbx/admin/installstream",
        &[("X-EFBX-Access", &token)],
        br#"{"userID":"12345","stream":"public stream"}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(String::from_utf8_lossy(&response.body), "Invalid stream");

    // The port cannot write the stream of the installation, because the test
    // disables the backend of efbX.
    server.set_app_records_origin(None);
    let response = http_post(
        server.local_addr,
        "/efbx/admin/installstream",
        &[("X-EFBX-Access", &token)],
        br#"{"userID":"12345","stream":"beta"}"#,
    );
    assert_eq!(response.status, 500);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Install stream update failed: The service of efbX for the stream of the installation is not configured."
    );

    server.shutdown();
}

#[tokio::test]
async fn reports_the_update_of_the_backend() {
    let backend = MockBackend::start(vec![(
        "POST /version/checkVersion.php".to_owned(),
        serde_json::json!({
            "success": true,
            "deviceKnown": true,
            "userGroup": 1,
            "streamResolution": "authenticated",
            "latestVersion": "1.2.0",
            "autoDownload": "https://api2.efbx.io/update/efbX_Updater_1.2.0.exe",
            "updaterSha256": "a".repeat(64),
            "updaterSizeBytes": 1234
        })
        .to_string(),
    )]);
    let service = mock_session_service(backend.address);

    // Update checks are enabled in the consent of the privacy, so the update
    // of the backend is reported.
    let app_data = test_app_data();
    fs::write(
        app_data.join("PrivacyConsent.json"),
        br#"{"updateChecks":true}"#,
    )
    .expect("write the privacy consent");

    // The original compares the installed version with the version that the
    // backend publishes and starts the coordinator when they differ.
    let report = openefb_server::check_update(
        &service,
        &test_session(),
        Some("1.1.0"),
        Some(&app_data.join("PrivacyConsent.json")),
    )
    .await;
    assert_eq!(report.installed_version, "1.1.0");
    assert_eq!(report.latest_version.as_deref(), Some("1.2.0"));
    assert!(report.update_required);
    assert!(!report.requires_device_sign_in);
    assert_eq!(report.device_known, Some(true));
    assert_eq!(report.stream_resolution, "authenticated");
    assert_eq!(report.updater_size_bytes, Some(1234));
    assert_eq!(report.source, "version_check");
    assert!(report.detail.is_empty());

    // The original sends the installed version and the identity of the device
    // to the backend.
    let requests = backend.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("\"currentVersion\":\"1.1.0\"")),
        "the version check did not name the installed version: {requests:?}"
    );
}

#[tokio::test]
async fn reports_the_device_that_has_to_sign_in_for_the_update() {
    let backend = MockBackend::start(vec![(
        "POST /version/checkVersion.php".to_owned(),
        serde_json::json!({
            "success": true,
            "deviceKnown": false,
            "latestVersion": "1.2.0",
            "autoDownload": "https://api2.efbx.io/update/efbX_Updater_1.2.0.exe"
        })
        .to_string(),
    )]);
    let service = mock_session_service(backend.address);

    // Update checks are enabled in the consent of the privacy, so the device
    // that has to sign in is still reported.
    let app_data = test_app_data();
    fs::write(
        app_data.join("PrivacyConsent.json"),
        br#"{"updateChecks":true}"#,
    )
    .expect("write the privacy consent");

    // The original starts without the update when the backend does not know
    // the device.
    let report = openefb_server::check_update(
        &service,
        &test_session(),
        Some("1.1.0"),
        Some(&app_data.join("PrivacyConsent.json")),
    )
    .await;
    assert!(!report.update_required);
    assert!(report.requires_device_sign_in);
    assert_eq!(report.device_known, Some(false));
    assert_eq!(report.source, "device_sign_in_required");
}

#[tokio::test]
async fn skips_the_update_check_when_update_checks_are_disabled() {
    let backend = MockBackend::start(vec![(
        "POST /version/checkVersion.php".to_owned(),
        serde_json::json!({
            "success": true,
            "deviceKnown": true,
            "latestVersion": "1.2.0",
            "autoDownload": "https://api2.efbx.io/update/efbX_Updater_1.2.0.exe",
            "updaterSha256": "a".repeat(64),
            "updaterSizeBytes": 1234
        })
        .to_string(),
    )]);
    let service = mock_session_service(backend.address);

    // Update checks are not enabled in the consent of the privacy, so the
    // update is skipped and the backend is never asked.
    let app_data = test_app_data();
    let report = openefb_server::check_update(
        &service,
        &test_session(),
        Some("1.1.0"),
        Some(&app_data.join("PrivacyConsent.json")),
    )
    .await;
    assert!(!report.update_required);
    assert_eq!(report.source, "update_checks_disabled");
    let requests = backend.requests();
    assert!(
        requests.is_empty(),
        "the version check was not skipped: {requests:?}"
    );
}

/// Opens a response that the connector keeps open.
fn open_stream(address: SocketAddr, path: &str, headers: &[(&str, &str)]) -> TcpStream {
    let mut stream = TcpStream::connect(address).expect("connect to OpenEFB server");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {address}\r\n").expect("write request");
    write!(stream, "Connection: close\r\n").expect("write request headers");
    for (name, value) in headers {
        write!(stream, "{name}: {value}\r\n").expect("write request header");
    }
    write!(stream, "\r\n").expect("finish request headers");
    stream
}

/// Reads a stream until it carries the marker.
fn read_stream_until(stream: &mut TcpStream, events: &mut String, marker: &str) {
    let mut buffer = [0_u8; 4096];
    while !events.contains(marker) {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => events.push_str(&String::from_utf8_lossy(&buffer[..read])),
            Err(_) => break,
        }
    }
}

/// The settings of an account that carry the directories of the simulators.
fn msfs_settings(exe_path: &str, working_directory: &str) -> Vec<u8> {
    serde_json::json!({
        "root": {
            "loggedInUserID": "12345"
        },
        "12345": {
            "index": {
                "msfsDirectories": {
                    "sims": {
                        "MSFS": {
                            "launch": {
                                "sim": "2020",
                                "exeName": "FlightSimulator.exe",
                                "exePath": exe_path,
                                "workingDirectory": working_directory,
                                "detected": true
                            }
                        },
                        "MSFS2024": {
                            "launch": {
                                "sim": "2024",
                                "exeName": "FlightSimulator2024.exe",
                                "exePath": exe_path,
                                "workingDirectory": working_directory,
                                "detected": true
                            }
                        }
                    }
                }
            }
        }
    })
    .to_string()
    .into_bytes()
}

#[test]
fn reports_the_simulator_of_the_settings() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        msfs_settings("D:\\Games\\FlightSimulator2024.exe", "D:\\Games"),
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/msfslauncher",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(response.header("pragma"), Some("no-cache"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid launcher JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["source"], serde_json::json!("settings_json"));
    assert_eq!(body["msfs2024"]["source"], serde_json::json!("settings"));
    assert_eq!(body["msfs2024"]["detected"], serde_json::json!(true));
    assert_eq!(
        body["msfs2024"]["exePath"],
        serde_json::json!("D:\\Games\\FlightSimulator2024.exe")
    );
    assert_eq!(
        body["msfs2024"]["workingDirectory"],
        serde_json::json!("D:\\Games")
    );
    assert_eq!(body["msfs2024"]["sim"], serde_json::json!("2024"));
    assert_eq!(
        body["msfs2020"]["exeName"],
        serde_json::json!("FlightSimulator.exe")
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_invalid_requests_of_the_launcher() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        msfs_settings("D:\\Games\\missing\\FlightSimulator2024.exe", "D:\\Games"),
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original accepts the name of the simulator in several shapes.
    let response = http_post(
        server.local_addr,
        "/efbx/launcher",
        &[("X-EFBX-Access", &token)],
        br#"{"sim":"MSFS 2022"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_sim"));
    assert_eq!(
        body["message"],
        serde_json::json!("POST parameter must be either 2020 or 2024.")
    );

    let response = http_post(
        server.local_addr,
        "/efbx/launcher",
        &[("X-EFBX-Access", &token)],
        b"version=2024",
    );
    assert_eq!(response.status, 404);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("sim_exe_not_detected"));
    assert_eq!(body["sim"], serde_json::json!("2024"));
    assert_eq!(body["simKey"], serde_json::json!("MSFS2024"));
    assert_eq!(body["source"], serde_json::json!("settings"));
    assert_eq!(body["settingsPathFound"], serde_json::json!(true));
    assert_eq!(
        body["exePath"],
        serde_json::json!("D:\\Games\\missing\\FlightSimulator2024.exe")
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn guards_the_routes_of_the_launchpad() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original only lets the desktop WebView configure the Launchpad.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/launchpad/scan",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("desktop_webview_only"));

    // The Launchpad needs the entitlement of the account.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/launchpad/scan",
        &[
            ("X-EFBX-Access", &token),
            ("User-Agent", "Mozilla/5.0 efbX-WebView/1.0"),
        ],
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("premium_apps_required"));
    assert_eq!(
        body["detail"],
        serde_json::json!("Launchpad requires an active Premium Apps subscription.")
    );

    server.set_account_status(openefb_server::AccountStatus {
        user_group: 2,
        is_premium: true,
        is_founder: false,
    });

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/launchpad/scan",
        &[
            ("X-EFBX-Access", &token),
            ("User-Agent", "Mozilla/5.0 efbX-WebView/1.0"),
        ],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid scan JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert!(body["count"].is_number());
    assert!(body["executables"].is_array());

    server.shutdown();
}

#[test]
fn stores_the_configuration_of_the_launchpad() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_account_status(openefb_server::AccountStatus {
        user_group: 2,
        is_premium: true,
        is_founder: false,
    });

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);
    let agent = ("User-Agent", "Mozilla/5.0 efbX-WebView/1.0");

    // The original refuses an entry that is not a full path of an
    // executable.
    let response = http_post(
        server.local_addr,
        "/efbx/launchpad/config",
        &[("X-EFBX-Access", &token), agent],
        br#"{"executables":[{"path":"companion.exe","trigger":"simStart"}]}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!(
            "Every Launchpad entry must be a full .exe path and cannot point to efbX or the simulator."
        )
    );

    // The original refuses a trigger that it does not know.
    let response = http_post(
        server.local_addr,
        "/efbx/launchpad/config",
        &[("X-EFBX-Access", &token), agent],
        br#"{"executables":[{"path":"C:\\Tools\\companion.exe","trigger":"takeoff"}]}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Choose simStart or aircraftLoad as the Launchpad trigger.")
    );

    let response = http_post(
        server.local_addr,
        "/efbx/launchpad/config",
        &[("X-EFBX-Access", &token), agent],
        br#"{"executables":[{"path":"C:\\Tools\\companion.exe","trigger":"simStart","sim":"MSFS2024","arguments":"--port 8080"}]}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["count"], serde_json::json!(1));
    assert_eq!(
        body["executables"][0]["name"],
        serde_json::json!("companion")
    );
    assert_eq!(
        body["executables"][0]["path"],
        serde_json::json!("C:\\Tools\\companion.exe")
    );
    assert_eq!(
        body["executables"][0]["trigger"],
        serde_json::json!("simStart")
    );
    assert_eq!(body["executables"][0]["sim"], serde_json::json!("MSFS2024"));
    assert_eq!(
        body["executables"][0]["arguments"],
        serde_json::json!("--port 8080")
    );
    assert_eq!(
        body["executables"][0]["source"],
        serde_json::json!("manual")
    );

    // The original keeps the configuration in the file `Launchpad.json`.
    let stored: serde_json::Value = serde_json::from_slice(
        &fs::read(app_data.join("Launchpad.json")).expect("read the Launchpad file"),
    )
    .expect("valid Launchpad JSON");
    assert_eq!(stored["executables"].as_array().map(Vec::len), Some(1));
    assert!(stored["updatedUtc"]
        .as_str()
        .expect("the moment of the change")
        .ends_with('Z'));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/launchpad/config",
        &[("X-EFBX-Access", &token), agent],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid config JSON");
    assert_eq!(body["count"], serde_json::json!(1));
    assert_eq!(
        body["executables"][0]["path"],
        serde_json::json!("C:\\Tools\\companion.exe")
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn reports_the_state_of_the_installation() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/apps/install/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid status JSON");
    // The original names the fields of the state in PascalCase.
    assert_eq!(body["Active"], serde_json::json!(false));
    assert_eq!(body["FolderName"], serde_json::json!(""));
    assert_eq!(body["RepoId"], serde_json::json!(""));
    assert_eq!(body["Percent"], serde_json::json!(0));
    assert_eq!(body["Stage"], serde_json::json!(""));
    assert_eq!(body["Succeeded"], serde_json::json!(false));
    assert_eq!(body["Error"], serde_json::json!(""));
    assert_eq!(body["PremiumFallback"], serde_json::json!(false));
    assert_eq!(body["BinReady"], serde_json::json!(false));

    server.shutdown();
}

#[test]
fn serves_the_archive_of_an_application() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/apps/install/bin?folderName=js",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("application/octet-stream")
    );
    assert_eq!(
        response.body,
        fs::read(frontend.root.join("js").join("app.bin")).expect("read the archive")
    );

    // The original answers the errors of this route as plain text.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/apps/install/bin",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.header("content-type"), Some("text/plain"));
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing folderName"
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/apps/install/bin?folderName=..%2Fsecret",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Invalid folderName"
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/apps/install/bin?folderName=missing",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 404);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "app.bin not found for missing"
    );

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

#[test]
fn refuses_the_invalid_requests_of_the_repair() {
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

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);
    let repair = ("X-EFBX-Logbook-Repair", "1");

    // The repair needs the subscription of the account.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/repair",
        &[("X-EFBX-Access", &token), repair],
        br#"{"ids":["1","2"]}"#,
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("premium_apps_required"));

    server.set_account_status(openefb_server::AccountStatus {
        user_group: 2,
        is_premium: true,
        is_founder: false,
    });

    // The original only accepts the request of the frontend.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/repair",
        &[("X-EFBX-Access", &token)],
        br#"{"ids":["1","2"]}"#,
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("Invalid repair request"));

    // The original merges at least two and at most twelve flights.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/repair",
        &[("X-EFBX-Access", &token), repair],
        br#"{"ids":["1"]}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("Choose between 2 and 12 distinct flights.")
    );

    // The original names the flight that it does not know.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/repair",
        &[("X-EFBX-Access", &token), repair],
        br#"{"ids":["1","9"]}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("Flight not found: 9"));

    // The original refuses the repair when the flights changed since the
    // preview.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/repair",
        &[("X-EFBX-Access", &token), repair],
        br#"{"ids":["1","2"],"commit":true,"revision":"0000000000000000000000000000000000000000000000000000000000000000"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("The flights changed since preview. Analyse again.")
    );

    // The original answers a body that it cannot read with the failure of the
    // repair.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/logbook/repair",
        &[("X-EFBX-Access", &token), repair],
        b"not json",
    );
    assert_eq!(response.status, 500);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("Repair failed without modifying the logbook.")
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

/// Escapes the value of a query parameter.
fn encode_query_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

#[test]
fn serves_the_current_flight_of_the_pilot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original answers an empty object when it follows no flight.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/current",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(
        response.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(response.body, br#"{}"#);

    // The tracker follows the first snapshot of the simulator.
    let now = SystemTime::now();
    server.publish_sim_state(
        FlightMoment {
            utc: now,
            latitude: 51.47,
            longitude: -0.4543,
            altitude_ft: 0.0,
            ground_speed_kt: 0.0,
            on_ground: true,
            vertical_speed_fps: 0.0,
            engines_running: vec![false],
        }
        .state(),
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
    assert_eq!(body["AircraftTitle"], serde_json::json!("A320"));
    assert_eq!(body["Status"], serde_json::json!("tracking"));
    assert_eq!(body["flightPhase"], serde_json::json!("parked"));
    assert_eq!(body["activelyTracking"], serde_json::json!(true));
    assert_eq!(body["landings"], serde_json::json!(0));
    assert_eq!(body["MaxEnginesRun"], serde_json::json!(0));
    assert_eq!(body["ConnectionDropped"], serde_json::json!(false));
    let identifier = body["Id"].as_str().expect("the identifier of the flight");
    assert!(
        identifier.ends_with("_a320"),
        "the identifier: {identifier}"
    );
    assert_eq!(identifier.len(), "20240504_120000_a320".len());
    let samples = body["Samples"]
        .as_array()
        .expect("the samples of the flight");
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0]["OnGround"], serde_json::json!(true));
    assert_eq!(samples[0]["AltFt"], serde_json::json!(0.0));
    assert_eq!(samples[0]["Lat"], serde_json::json!(51.47));
    assert_eq!(samples[0]["Lon"], serde_json::json!(-0.4543));

    // The query `includeSamples=false` leaves the samples of the route out.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/current?includeSamples=false",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid flight JSON");
    assert!(body.get("Samples").is_none());
    assert_eq!(body["Id"], serde_json::json!(identifier));
    assert_eq!(body["activelyTracking"], serde_json::json!(true));

    server.shutdown();
}

#[test]
fn serves_the_live_track_of_the_pilot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    // The original answers an empty track when it follows no flight.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/current/track",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("cache-control"),
        Some("no-cache, must-revalidate")
    );
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid track JSON");
    assert_eq!(body["active"], serde_json::json!(false));
    assert_eq!(body["revision"], serde_json::json!("none"));
    assert_eq!(body["points"], serde_json::json!([]));

    let now = SystemTime::now();
    server.publish_sim_state(
        FlightMoment {
            utc: now,
            latitude: 51.47,
            longitude: -0.4543,
            altitude_ft: 0.0,
            ground_speed_kt: 0.0,
            on_ground: true,
            vertical_speed_fps: 0.0,
            engines_running: vec![true],
        }
        .state(),
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/current/track",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("cache-control"),
        Some("no-cache, must-revalidate")
    );
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid track JSON");
    assert_eq!(body["active"], serde_json::json!(true));
    assert_eq!(body["status"], serde_json::json!("tracking"));
    assert_eq!(body["flightPhase"], serde_json::json!("parked"));
    let points = body["points"].as_array().expect("the points of the track");
    assert_eq!(points.len(), 1);
    let point = points[0].as_array().expect("a point of the track");
    assert_eq!(point.len(), 5);
    assert_eq!(point[0], serde_json::json!(51.47));
    assert_eq!(point[1], serde_json::json!(-0.4543));
    assert_eq!(point[2], serde_json::json!(0.0));
    assert_eq!(point[3], serde_json::json!(true));
    assert!(point[4]
        .as_str()
        .expect("the moment of the point")
        .ends_with('Z'));

    // The original names the revision of the track with its digest.
    let revision = body["revision"]
        .as_str()
        .expect("the revision of the track");
    let etag = response.header("etag").expect("the tag of the track");
    assert_eq!(
        etag,
        format!("\"{}\"", sha256_hex_uppercase(revision.as_bytes()))
    );

    // The original answers with 304 when the frontend holds the revision.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/current/track",
        &[("X-EFBX-Access", &token), ("If-None-Match", etag)],
    );
    assert_eq!(response.status, 304);
    assert!(response.body.is_empty());

    server.shutdown();
}

#[test]
fn answers_the_difference_of_the_live_track() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let now = SystemTime::now();
    let start = now - Duration::from_secs(12);
    server.publish_sim_state(
        FlightMoment {
            utc: start,
            latitude: 51.47,
            longitude: -0.4543,
            altitude_ft: 0.0,
            ground_speed_kt: 0.0,
            on_ground: true,
            vertical_speed_fps: 0.0,
            engines_running: vec![true],
        }
        .state(),
    );

    let first = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/current/track",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(first.status, 200);
    let first_body: serde_json::Value =
        serde_json::from_slice(&first.body).expect("valid track JSON");
    let revision = first_body["revision"]
        .as_str()
        .expect("the revision of the track")
        .to_owned();
    let flight_id = first_body["flightId"]
        .as_str()
        .expect("the identifier of the flight")
        .to_owned();

    // The aircraft takes off and climbs.
    server.publish_sim_state(
        FlightMoment {
            utc: start + Duration::from_secs(10),
            latitude: 51.48,
            longitude: -0.4543,
            altitude_ft: 3_000.0,
            ground_speed_kt: 250.0,
            on_ground: false,
            vertical_speed_fps: 0.0,
            engines_running: vec![true],
        }
        .state(),
    );
    server.publish_sim_state(
        FlightMoment {
            utc: now,
            latitude: 51.485,
            longitude: -0.4543,
            altitude_ft: 5_000.0,
            ground_speed_kt: 280.0,
            on_ground: false,
            vertical_speed_fps: 5.0,
            engines_running: vec![true],
        }
        .state(),
    );

    // The original answers the whole track when it does not know the
    // revision that the frontend holds.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/current/track?delta=1",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid track JSON");
    assert_eq!(body["mode"], serde_json::json!("snapshot"));
    assert_eq!(body["active"], serde_json::json!(true));
    assert_eq!(body["flightId"], serde_json::json!(flight_id));
    assert_eq!(body["status"], serde_json::json!("airborne"));
    assert_eq!(body["flightPhase"], serde_json::json!("cruising"));
    assert_eq!(body["totalPoints"], serde_json::json!(3));
    assert_eq!(
        body["points"]
            .as_array()
            .expect("the points of the track")
            .len(),
        3
    );

    // The original answers the difference of the points when the frontend
    // holds the revision of the track.
    let query = format!(
        "/efbx/flights/current/track?delta=1&flightId={}&baseRevision={}",
        encode_query_value(&flight_id),
        encode_query_value(&revision)
    );
    let response = http_request(
        server.local_addr,
        "GET",
        &query,
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid track JSON");
    assert_eq!(body["mode"], serde_json::json!("delta"));
    assert_eq!(body["flightId"], serde_json::json!(flight_id));
    assert_eq!(body["baseRevision"], serde_json::json!(revision));
    assert_eq!(body["start"], serde_json::json!(1));
    assert_eq!(body["deleteCount"], serde_json::json!(0));
    assert_eq!(body["totalPoints"], serde_json::json!(3));
    let points = body["points"]
        .as_array()
        .expect("the points of the difference");
    assert_eq!(points.len(), 2);
    assert_eq!(points[0][0], serde_json::json!(51.48));
    assert_eq!(points[1][0], serde_json::json!(51.485));

    server.shutdown();
}

#[test]
fn serves_the_visited_countries_of_the_logbook() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let flights = app_data.join("Flights");
    fs::create_dir_all(&flights).expect("create the flights directory");
    fs::write(
        flights.join("logbook.json"),
        br#"[{"id":"1","date":"2024-05-04","departure":"EDDF","arrival":"EDDM","outLatLon":[50.03,8.57],"inLatLon":[48.35,11.79],"landingEvents":[]}]"#,
    )
    .expect("write the logbook file");
    server.set_app_data_root(Some(app_data.clone()));
    server.set_airport_lookup(vec![
        openefb_server::AirportLookupItem {
            ident: "EDDF".to_owned(),
            iata_code: Some("FRA".to_owned()),
            name: Some("Frankfurt am Main Airport".to_owned()),
            municipality: Some("Frankfurt am Main".to_owned()),
            iso_country: Some("DE".to_owned()),
            iso_region: Some("HE".to_owned()),
            airport_type: Some("large_airport".to_owned()),
            latitude_deg: 50.0333,
            longitude_deg: 8.5706,
        },
        openefb_server::AirportLookupItem {
            ident: "EDDM".to_owned(),
            iata_code: Some("MUC".to_owned()),
            name: Some("Munich Airport".to_owned()),
            municipality: Some("Munich".to_owned()),
            iso_country: Some("DE".to_owned()),
            iso_region: Some("BY".to_owned()),
            airport_type: Some("large_airport".to_owned()),
            latitude_deg: 48.3538,
            longitude_deg: 11.7861,
        },
    ]);

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook/countries",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("private, no-cache"));
    assert_eq!(response.header("vary"), None);
    assert_eq!(
        response.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    let etag = response
        .header("etag")
        .expect("the tag of the answer")
        .to_owned();
    assert!(etag.starts_with('"') && etag.ends_with('"'));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid countries JSON");
    assert_eq!(
        body["source"],
        serde_json::json!("saved_logbook_departures_and_arrivals")
    );
    assert_eq!(body["countryCount"], serde_json::json!(1));
    assert_eq!(body["airportCount"], serde_json::json!(2));
    assert_eq!(body["boundaryStatus"], serde_json::json!("ready"));
    assert_eq!(body["complete"], serde_json::json!(true));
    assert_eq!(body["airportLookupMatches"], serde_json::json!(2));
    assert_eq!(body["coordinateMatches"], serde_json::json!(0));
    let countries = body["countries"].as_array().expect("the countries");
    assert_eq!(countries.len(), 1);
    assert_eq!(countries[0]["isoCountry"], serde_json::json!("DE"));
    assert_eq!(countries[0]["name"], serde_json::json!("Germany"));
    assert_eq!(countries[0]["flagCode"], serde_json::json!("DE"));
    assert_eq!(
        countries[0]["flagPath"],
        serde_json::json!("/img/flags/DE.svg")
    );
    assert_eq!(countries[0]["airportCount"], serde_json::json!(2));
    assert_eq!(countries[0]["locationCount"], serde_json::json!(2));
    let airports = countries[0]["airports"].as_array().expect("the airports");
    assert_eq!(airports[0], serde_json::json!("EDDF"));
    assert_eq!(airports[1], serde_json::json!("EDDM"));

    // The original answers the countries without an answer when the frontend
    // holds the revision already.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook/countries",
        &[("X-EFBX-Access", &token), ("If-None-Match", &etag)],
    );
    assert_eq!(response.status, 304);
    assert!(response.body.is_empty());
    assert_eq!(response.header("etag"), Some(etag.as_str()));

    // The original also accepts the revision in the query of the request.
    let revision = body["revision"].as_str().expect("the revision");
    let query = format!(
        "/efbx/flights/logbook/countries?revision={}",
        encode_query_value(revision)
    );
    let response = http_request(
        server.local_addr,
        "GET",
        &query,
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 304);

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn resolves_the_country_of_a_flight_without_the_airport_lookup() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let flights = app_data.join("Flights");
    fs::create_dir_all(&flights).expect("create the flights directory");
    fs::write(
        flights.join("logbook.json"),
        br#"[{"id":"1","date":"2024-05-04","departure":"","arrival":"","outLatLon":[48.8584,2.2945],"inLatLon":[51.4706,-0.4619],"landingEvents":[]}]"#,
    )
    .expect("write the logbook file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook/countries",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid countries JSON");
    assert_eq!(body["countryCount"], serde_json::json!(2));
    assert_eq!(body["coordinateMatches"], serde_json::json!(2));
    assert_eq!(body["airportLookupMatches"], serde_json::json!(0));
    let countries = body["countries"].as_array().expect("the countries");
    let names: Vec<&str> = countries
        .iter()
        .map(|country| country["name"].as_str().expect("the name"))
        .collect();
    assert!(names.contains(&"France"), "{names:?}");
    assert!(names.contains(&"United Kingdom"), "{names:?}");

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn serves_the_map_of_the_visited_countries() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let flights = app_data.join("Flights");
    fs::create_dir_all(&flights).expect("create the flights directory");
    fs::write(
        flights.join("logbook.json"),
        br#"[{"id":"1","date":"2024-05-04","departure":"LFPG","arrival":"EGLL","outLatLon":[49.0097,2.5479],"inLatLon":[51.4706,-0.4619],"landingEvents":[]}]"#,
    )
    .expect("write the logbook file");
    server.set_app_data_root(Some(app_data.clone()));
    server.set_airport_lookup(vec![
        openefb_server::AirportLookupItem {
            ident: "LFPG".to_owned(),
            iata_code: Some("CDG".to_owned()),
            name: Some("Paris Charles de Gaulle Airport".to_owned()),
            municipality: Some("Paris".to_owned()),
            iso_country: Some("FR".to_owned()),
            iso_region: Some("J".to_owned()),
            airport_type: Some("large_airport".to_owned()),
            latitude_deg: 49.0097,
            longitude_deg: 2.5479,
        },
        openefb_server::AirportLookupItem {
            ident: "EGLL".to_owned(),
            iata_code: Some("LHR".to_owned()),
            name: Some("London Heathrow Airport".to_owned()),
            municipality: Some("London".to_owned()),
            iso_country: Some("GB".to_owned()),
            iso_region: Some("ENG".to_owned()),
            airport_type: Some("large_airport".to_owned()),
            latitude_deg: 51.4706,
            longitude_deg: -0.4619,
        },
    ]);

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook/countries/map",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("private, no-cache"));
    assert_eq!(response.header("vary"), Some("Accept-Encoding"));
    assert_eq!(response.header("content-encoding"), None);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid map JSON");
    assert_eq!(body["countryCount"], serde_json::json!(2));
    assert_eq!(
        body["countryGeoJson"]["type"],
        serde_json::json!("FeatureCollection")
    );
    let features = body["countryGeoJson"]["features"]
        .as_array()
        .expect("the features of the countries");
    assert!(!features.is_empty());
    assert!(features
        .iter()
        .any(|feature| feature["properties"]["isoCountry"] == serde_json::json!("FR")));
    assert_eq!(
        body["stateGeoJson"]["type"],
        serde_json::json!("FeatureCollection")
    );
    assert_eq!(
        body["airportGeoJson"]["type"],
        serde_json::json!("FeatureCollection")
    );
    let markers = body["airportGeoJson"]["features"]
        .as_array()
        .expect("the markers of the airports");
    assert_eq!(markers.len(), 2);
    assert_eq!(markers[0]["properties"]["ident"], serde_json::json!("LFPG"));
    assert_eq!(
        markers[0]["properties"]["isoCountry"],
        serde_json::json!("FR")
    );
    assert_eq!(markers[0]["properties"]["rank"], serde_json::json!(1));
    assert_eq!(
        markers[0]["geometry"]["coordinates"],
        serde_json::json!([2.5479, 49.0097])
    );

    // The original compresses the map when the frontend accepts it.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook/countries/map",
        &[
            ("X-EFBX-Access", &token),
            ("Accept-Encoding", "gzip, deflate"),
        ],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-encoding"), Some("gzip"));
    assert_eq!(response.header("vary"), Some("Accept-Encoding"));
    let mut document = Vec::new();
    flate2::read::GzDecoder::new(&response.body[..])
        .read_to_end(&mut document)
        .expect("decompress the map");
    let body: serde_json::Value = serde_json::from_slice(&document).expect("valid map JSON");
    assert_eq!(body["countryCount"], serde_json::json!(2));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

/// Builds a chart with one page that holds the given content.
fn chart_pdf(content: &str, annotations: bool) -> Vec<u8> {
    use lopdf::{Dictionary, Document, Object, Stream};

    let mut document = Document::with_version("1.7");
    let pages_id = document.new_object_id();
    let page_id = document.new_object_id();
    let content_id = document.new_object_id();

    let mut resources = Dictionary::new();
    resources.set(
        b"ProcSet",
        Object::Array(vec![Object::Name(b"PDF".to_vec())]),
    );
    let resources_id = document.add_object(resources);

    let mut page = Dictionary::new();
    page.set(b"Type", Object::Name(b"Page".to_vec()));
    page.set(b"Parent", Object::Reference(pages_id));
    page.set(
        b"MediaBox",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(0),
            Object::Integer(200),
            Object::Integer(100),
        ]),
    );
    page.set(b"Resources", Object::Reference(resources_id));
    page.set(b"Contents", Object::Reference(content_id));
    if annotations {
        page.set(
            b"Annots",
            Object::Array(vec![Object::Reference(document.new_object_id())]),
        );
    }
    document.objects.insert(page_id, Object::Dictionary(page));

    let mut pages = Dictionary::new();
    pages.set(b"Type", Object::Name(b"Pages".to_vec()));
    pages.set(b"Kids", Object::Array(vec![Object::Reference(page_id)]));
    pages.set(b"Count", Object::Integer(1));
    document.objects.insert(pages_id, Object::Dictionary(pages));

    let mut catalog = Dictionary::new();
    catalog.set(b"Type", Object::Name(b"Catalog".to_vec()));
    catalog.set(b"Pages", Object::Reference(pages_id));
    let catalog_id = document.add_object(catalog);

    document.objects.insert(
        content_id,
        Object::Stream(Stream::new(Dictionary::new(), content.as_bytes().to_vec())),
    );
    document.trailer.set(b"Root", Object::Reference(catalog_id));

    let mut bytes = Vec::new();
    document
        .save_to(&mut bytes)
        .expect("write the chart of the test");
    bytes
}

#[test]
fn reads_the_geometry_of_a_chart() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let chart = chart_pdf("0 0 1 RG 2 w 10 20 m 110 20 l S\n", false);
    let response = http_post(
        server.local_addr,
        "/efbx/charts/pdf-geometry?page=1",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/pdf"),
        ],
        &chart,
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid geometry JSON");
    assert_eq!(body["ok"], serde_json::json!(true));
    assert_eq!(body["source"], serde_json::json!("connector-pdfpig-v1"));
    assert_eq!(body["page"], serde_json::json!(1));
    assert_eq!(body["width"], serde_json::json!(200.0));
    assert_eq!(body["height"], serde_json::json!(100.0));
    assert_eq!(
        body["segments"],
        serde_json::json!([[10.0, 20.0, 110.0, 20.0]])
    );
    let fingerprint = body["fingerprint"].as_str().expect("the fingerprint");
    assert!(fingerprint.ends_with(":1"));
    assert_eq!(fingerprint.len(), 64 + 2);

    server.shutdown();
}

#[test]
fn asks_for_a_page_and_a_chart_of_the_geometry() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/charts/pdf-geometry",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/pdf"),
        ],
        b"%PDF-1.7\n",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["ok"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("A positive PDF page number is required.")
    );

    let response = http_post(
        server.local_addr,
        "/efbx/charts/pdf-geometry?page=0",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/pdf"),
        ],
        b"%PDF-1.7\n",
    );
    assert_eq!(response.status, 400);

    let response = http_post(
        server.local_addr,
        "/efbx/charts/pdf-geometry?page=1",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/pdf"),
        ],
        b"not a chart",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("A PDF request body is required.")
    );

    server.shutdown();
}

#[test]
fn gives_up_on_a_page_that_the_chart_does_not_hold() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let chart = chart_pdf("0 0 1 RG 10 20 m 110 20 l S\n", false);
    let response = http_post(
        server.local_addr,
        "/efbx/charts/pdf-geometry?page=4",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/pdf"),
        ],
        &chart,
    );
    assert_eq!(response.status, 422);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("The connector could not extract this PDF page.")
    );

    server.shutdown();
}

#[test]
fn answers_the_chart_of_the_night() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"accessCode":"stored-access","loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let chart = chart_pdf("0 0 1 RG 10 20 m 110 20 l S\n", false);
    let response = http_post(
        server.local_addr,
        "/efbx/charts/theme",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/pdf"),
        ],
        &chart,
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/pdf"));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(
        response.header("x-efbx-chart-theme"),
        Some("night-vector-v1")
    );
    assert_eq!(response.header("x-efbx-chart-cache"), Some("Miss"));
    assert!(response.body.starts_with(b"%PDF-"));

    // The original keeps the answer of the chart for half an hour.
    let response = http_post(
        server.local_addr,
        "/efbx/charts/theme",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/pdf"),
        ],
        &chart,
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("x-efbx-chart-cache"), Some("Hit"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn asks_for_the_account_and_the_kind_of_the_chart_of_the_night() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let chart = chart_pdf("0 0 1 RG 10 20 m 110 20 l S\n", false);
    let response = http_post(
        server.local_addr,
        "/efbx/charts/theme",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/pdf"),
        ],
        &chart,
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Signed-in user unavailable")
    );

    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"accessCode":"stored-access","loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    let response = http_post(
        server.local_addr,
        "/efbx/charts/theme",
        &[("X-EFBX-Access", &token), ("Content-Type", "text/plain")],
        &chart,
    );
    assert_eq!(response.status, 415);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("Expected application/pdf"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn gives_up_on_a_chart_that_holds_annotations() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"accessCode":"stored-access","loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
    server.set_app_data_root(Some(app_data.clone()));

    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    let token = bootstrap_token(&index);

    let chart = chart_pdf("0 0 1 RG 10 20 m 110 20 l S\n", true);
    let response = http_post(
        server.local_addr,
        "/efbx/charts/theme",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "application/pdf"),
        ],
        &chart,
    );
    assert_eq!(response.status, 422);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Chart vector conversion failed")
    );
    assert_eq!(
        body["exceptionType"],
        serde_json::json!("NotSupportedException")
    );
    assert_eq!(
        body["detail"],
        serde_json::json!("PDF annotations require the original viewer.")
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

/// A tiny HTTP/1.1 mock of a service of the weather.
///
/// The mock answers every connection with the same status and body and
/// records the requests it received, so that the test can assert on them
/// after the route answered.
struct MockWeather {
    address: SocketAddr,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}

impl MockWeather {
    fn start(status: u16, body: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock service");
        let address = listener.local_addr().expect("mock service address");
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));

        let recorded = Arc::clone(&requests);
        let body = body.to_owned();
        let reason = match status {
            200 => "OK",
            404 => "Not Found",
            500 => "Internal Server Error",
            _ => "Unknown",
        };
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
            if let Ok(mut recorded) = recorded.lock() {
                recorded.push(String::from_utf8_lossy(&request).into_owned());
            }
            let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            let _ = stream.write_all(response.as_bytes());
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

/// The token of the shell of a test.
fn shell_token(server: &openefb_server::ServerHandle) -> String {
    server.bind_account("12345").expect("bind the test account");
    let index = http_get(server.local_addr, "/");
    bootstrap_token(&index)
}

#[test]
fn relays_the_weather_of_vatsim() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockWeather::start(200, r#"[{"icao":"KJFK","information":"KJFK info"}]"#);
    server.set_weather_endpoints(
        Some(format!("http://{}/vatsim", service.address)),
        None,
        None,
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/weather/vatsim-atis",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        r#"[{"icao":"KJFK","information":"KJFK info"}]"#
    );

    // The original keeps the answer of the service for half a minute.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/weather/vatsim-atis",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(service.requests().len(), 1);

    server.shutdown();
}

#[test]
fn asks_for_the_place_of_the_daylight() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockWeather::start(200, r#"{"results":{"sunrise":"06:00:00"}}"#);
    server.set_weather_endpoints(
        None,
        Some(format!("http://{}/daylight", service.address)),
        None,
    );

    for path in [
        "/efbx/weather/daylight",
        "/efbx/weather/daylight?lat=51.5",
        "/efbx/weather/daylight?lat=north&lng=0",
        "/efbx/weather/daylight?lat=91&lng=0",
        "/efbx/weather/daylight?lat=0&lng=181",
    ] {
        let response = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
        assert_eq!(response.status, 400, "the answer of {path}");
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid error JSON");
        assert_eq!(
            body["error"],
            serde_json::json!("invalid_daylight_coordinates")
        );
    }
    assert!(service.requests().is_empty());

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/weather/daylight?lat=51.5&lng=-0.1",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        r#"{"results":{"sunrise":"06:00:00"}}"#
    );
    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /daylight?lat=51.5&lng=-0.1 "));

    server.shutdown();
}

#[test]
fn asks_for_the_airport_of_the_atis() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockWeather::start(200, r#"[{"icao":"KJFK"}]"#);
    server.set_weather_endpoints(None, None, Some(format!("http://{}/atis", service.address)));

    for path in [
        "/efbx/weather/faa-atis",
        "/efbx/weather/faa-atis?icao=KJF",
        "/efbx/weather/faa-atis?icao=KJ-FK",
    ] {
        let response = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
        assert_eq!(response.status, 400, "the answer of {path}");
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid error JSON");
        assert_eq!(body["error"], serde_json::json!("invalid_atis_station"));
    }
    assert!(service.requests().is_empty());

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/weather/faa-atis?icao=kjfk",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        r#"[{"icao":"KJFK"}]"#
    );
    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /atis/KJFK "));

    server.shutdown();
}

#[test]
fn reports_the_failure_of_a_service_of_the_weather() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockWeather::start(500, "[]");
    server.set_weather_endpoints(
        Some(format!("http://{}/vatsim", service.address)),
        None,
        None,
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/weather/vatsim-atis",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 502);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("avwx_upstream_unavailable")
    );

    server.shutdown();
}

#[test]
fn refuses_a_service_that_answers_another_kind_of_json() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original expects an array of the ATIS of VATSIM.
    let service = MockWeather::start(200, r#"{"icao":"KJFK"}"#);
    server.set_weather_endpoints(
        Some(format!("http://{}/vatsim", service.address)),
        None,
        None,
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/weather/vatsim-atis",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("avwx_upstream_unavailable")
    );

    server.shutdown();
}

/// Builds a runway of the test dataset.
fn test_runway(ident: &str, low: &str, high: &str) -> openefb_server::Runway {
    openefb_server::Runway {
        id: 269,
        airport_ref: 31874,
        airport_ident: ident.to_owned(),
        length_ft: Some(14511),
        width_ft: Some(200),
        surface: "ASP".to_owned(),
        lighted: 1,
        closed: 0,
        le_ident: low.to_owned(),
        le_latitude_deg: Some(40.6323),
        le_longitude_deg: Some(-73.7714),
        le_elevation_ft: Some(13.0),
        le_heading_deg_t: Some(43.4),
        le_displaced_threshold_ft: None,
        he_ident: high.to_owned(),
        he_latitude_deg: Some(40.6614),
        he_longitude_deg: Some(-73.8064),
        he_elevation_ft: Some(13.0),
        he_heading_deg_t: Some(223.4),
        he_displaced_threshold_ft: None,
    }
}

#[test]
fn answers_the_runways_of_an_airport() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    server.set_runway_dataset(vec![
        test_runway("KJFK", "04L", "22R"),
        test_runway("KJFK", "04R", "22L"),
        test_runway("EGLL", "09L", "27R"),
    ]);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/runways?icao=KJFK",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(response.header("cache-control"), Some("no-store"));

    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid runway JSON");
    assert_eq!(body.as_array().map(Vec::len), Some(2));
    assert_eq!(body[0]["airport_ident"], serde_json::json!("KJFK"));
    assert_eq!(body[0]["le_ident"], serde_json::json!("04L"));
    assert_eq!(body[0]["length_ft"], serde_json::json!(14511));
    assert_eq!(body[1]["he_ident"], serde_json::json!("22L"));

    server.shutdown();
}

#[test]
fn refuses_an_airport_that_the_original_refuses() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    server.set_runway_dataset(vec![test_runway("KJFK", "04L", "22R")]);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/runways?icao=KJ%20FK",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        response.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("invalid airport identifier")
    );

    server.shutdown();
}

#[test]
fn reports_the_runways_that_are_not_ready() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/runways?icao=KJFK",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 503);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("runway data is not ready"));

    server.shutdown();
}

/// A tiny HTTP/1.1 mock of the tiles of the map.
///
/// The mock answers the metadata of the tiles and the tiles themselves, so
/// that the route of the intersections can be tested without the network.
struct MockTiles {
    address: SocketAddr,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}

impl MockTiles {
    fn start(tile: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock service");
        let address = listener.local_addr().expect("mock service address");
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));

        let recorded = Arc::clone(&requests);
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
            if let Ok(mut recorded) = recorded.lock() {
                recorded.push(text.clone());
            }
            let (body, content_type) = if text.starts_with("GET /planet ") {
                (
                    format!(
                        "{{\"tiles\":[\"http://{address}/tiles/{{z}}/{{x}}/{{y}}.pbf\"],\"maxzoom\":14,\"scheme\":\"xyz\"}}"
                    )
                    .into_bytes(),
                    "application/json",
                )
            } else {
                (tile.clone(), "application/x-protobuf")
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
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

/// Writes a number of the protocol buffers into a tile.
fn push_varint(buffer: &mut Vec<u8>, field: u32, value: u64) {
    push_key(buffer, field, 0);
    push_value(buffer, value);
}

/// Writes a text of the protocol buffers into a tile.
fn push_bytes(buffer: &mut Vec<u8>, field: u32, value: &[u8]) {
    push_key(buffer, field, 2);
    push_value(buffer, value.len() as u64);
    buffer.extend_from_slice(value);
}

/// Writes a list of numbers of the protocol buffers into a tile.
fn push_packed(buffer: &mut Vec<u8>, field: u32, values: &[u64]) {
    let mut packed = Vec::new();
    for value in values {
        push_value(&mut packed, *value);
    }
    push_bytes(buffer, field, &packed);
}

/// Writes a text of the dictionary of the tags into a tile.
fn push_value_text(buffer: &mut Vec<u8>, field: u32, text: &[u8]) {
    let mut value = Vec::new();
    push_bytes(&mut value, 1, text);
    push_bytes(buffer, field, &value);
}

/// Writes the name of a field of the protocol buffers into a tile.
fn push_key(buffer: &mut Vec<u8>, field: u32, wire: u32) {
    push_value(buffer, ((field as u64) << 3) | wire as u64);
}

/// Writes a number of the protocol buffers into a tile.
fn push_value(buffer: &mut Vec<u8>, value: u64) {
    let mut value = value;
    loop {
        let byte = (value & 0x7F) as u8;
        value >>= 7;
        if value == 0 {
            buffer.push(byte);
            return;
        }
        buffer.push(byte | 0x80);
    }
}

/// Builds a tile of the map with one taxiway.
fn mock_tile() -> Vec<u8> {
    let mut layer = Vec::new();
    push_bytes(&mut layer, 1, b"aeroway");
    push_bytes(&mut layer, 3, b"class");
    push_bytes(&mut layer, 3, b"ref");
    push_value_text(&mut layer, 4, b"taxiway");
    push_value_text(&mut layer, 4, b"A");
    push_varint(&mut layer, 5, 4096);

    let mut feature = Vec::new();
    push_varint(&mut feature, 1, 7);
    // The tags and the geometry of a feature of a tile are packed.
    push_packed(&mut feature, 2, &[0, 0, 1, 1]);
    push_varint(&mut feature, 3, 2);
    // A line of two points: a move to and a line to.
    push_packed(&mut feature, 4, &[9, 0, 0, 10, 200, 200]);
    push_bytes(&mut layer, 2, &feature);

    let mut tile = Vec::new();
    push_bytes(&mut tile, 3, &layer);
    tile
}

#[test]
fn answers_the_intersections_of_an_airport() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let tiles = MockTiles::start(mock_tile());
    server.set_intersection_metadata_url(&format!("http://{}/planet", tiles.address));
    server.set_runway_dataset(vec![test_runway("KJFK", "04L", "22R")]);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/runways/intersections?icao=KJFK",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(response.header("cache-control"), Some("no-store"));

    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["icao"], serde_json::json!("KJFK"));
    assert_eq!(body["airportName"], serde_json::json!(""));
    assert_eq!(
        body["source"],
        serde_json::json!("OpenFreeMap / OpenStreetMap")
    );
    assert_eq!(body["estimated"], serde_json::json!(true));
    assert_eq!(
        body["distanceReference"],
        serde_json::json!("physical_runway_end")
    );
    assert_eq!(body["stale"], serde_json::json!(false));
    assert!(body["generatedUtc"].is_string());
    assert!(body["geometryRevision"].is_string());
    let runways = body["runways"]
        .as_array()
        .expect("the runways of the airport");
    assert_eq!(runways.len(), 2);
    assert_eq!(runways[0]["runway"], serde_json::json!("04L"));
    assert_eq!(runways[0]["reciprocalRunway"], serde_json::json!("22R"));
    assert_eq!(runways[0]["intersectionCount"], serde_json::json!(0));
    assert_eq!(runways[1]["runway"], serde_json::json!("22R"));

    // The original reads the metadata of the tiles and the tiles themselves.
    let requests = tiles.requests();
    assert!(requests
        .iter()
        .any(|request| request.starts_with("GET /planet ")));
    assert!(requests
        .iter()
        .any(|request| request.starts_with("GET /tiles/14/")));

    server.shutdown();
}

#[test]
fn answers_the_intersections_of_one_runway() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let tiles = MockTiles::start(mock_tile());
    server.set_intersection_metadata_url(&format!("http://{}/planet", tiles.address));
    server.set_runway_dataset(vec![test_runway("KJFK", "04L", "22R")]);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/runways/intersections?icao=KJFK&runway=04L",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["runway"], serde_json::json!("04L"));
    assert_eq!(body["reciprocalRunway"], serde_json::json!("22R"));
    assert!(body["lengthM"].is_i64());
    assert!(body["headingDeg"].is_f64());
    assert!(body["intersections"].is_array());
    assert_eq!(body["intersectionCount"], serde_json::json!(0));

    server.shutdown();
}

#[test]
fn refuses_the_intersections_without_an_airport() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/runways/intersections",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("missing_icao"));

    server.shutdown();
}

#[test]
fn refuses_the_airport_that_the_original_refuses() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let tiles = MockTiles::start(mock_tile());
    server.set_intersection_metadata_url(&format!("http://{}/planet", tiles.address));
    server.set_runway_dataset(vec![test_runway("KJFK", "04L", "22R")]);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/runways/intersections?icao=KJ-FK",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_icao"));
    assert_eq!(body["icao"], serde_json::json!("KJ-FK"));

    server.shutdown();
}

#[test]
fn reports_the_intersections_of_an_airport_that_is_not_ready() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/runways/intersections?icao=KJFK",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 503);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("runway_data_not_ready"));

    server.shutdown();
}

/// A tiny HTTP/1.1 mock of the service that connects Navigraph.
///
/// The mock answers one request per connection with a scripted status and
/// body and records the requests that it received, so the test can assert on
/// them after the route answered.
struct MockNavigraph {
    address: SocketAddr,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}

impl MockNavigraph {
    fn start(responses: Vec<(u16, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock service");
        let address = listener.local_addr().expect("mock service address");
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));

        let recorded = Arc::clone(&requests);
        std::thread::spawn(move || {
            for (status, body) in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let request = read_request(&mut stream);
                if let Ok(mut recorded) = recorded.lock() {
                    recorded.push(request);
                }
                let response = format!(
                    "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    reason_phrase(status),
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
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
fn publishes_the_session_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));
    server.bind_account("12345").expect("bind the test account");
    write_navigraph_credentials(&users_root, "12345", "12345");

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/navigraph/session",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["connected"], serde_json::json!(true));
    assert_eq!(body["refresh_token_available"], serde_json::json!(true));
    assert_eq!(body["access_token"], serde_json::json!("access"));
    assert_eq!(body["expires_in"], serde_json::json!("3600"));
    assert_eq!(body["token_type"], serde_json::json!("Bearer"));

    let _ = fs::remove_dir_all(&users_root);
    server.shutdown();
}

#[test]
fn reports_no_session_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));
    server.bind_account("12345").expect("bind the test account");

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/navigraph/session",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["connected"], serde_json::json!(false));
    assert_eq!(body["refresh_token_available"], serde_json::json!(false));
    assert_eq!(body["access_token"], serde_json::json!(""));
    assert_eq!(body["expires_in"], serde_json::json!(""));
    assert_eq!(body["token_type"], serde_json::json!(""));

    let _ = fs::remove_dir_all(&users_root);
    server.shutdown();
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
fn removes_the_connection_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));
    server.bind_account("12345").expect("bind the test account");
    let path = write_navigraph_credentials(&users_root, "12345", "12345");

    let response = http_request(
        server.local_addr,
        "POST",
        "/efbx/navigraph/disconnect",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["connected"], serde_json::json!(false));
    assert!(!path.exists());

    let _ = fs::remove_dir_all(&users_root);
    server.shutdown();
}

#[test]
fn publishes_the_connection_of_navigraph_in_the_settings() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));
    write_navigraph_credentials(&users_root, "12345", "12345");

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/settings/get",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid settings JSON");
    assert_eq!(
        body["root"]["simbrief_access_token"],
        serde_json::json!("access")
    );
    assert_eq!(
        body["root"]["simbrief_expires_in"],
        serde_json::json!("3600")
    );
    assert_eq!(
        body["root"]["simbrief_token_type"],
        serde_json::json!("Bearer")
    );
    assert_eq!(
        body["root"]["simbrief_refresh_token_available"],
        serde_json::json!(true)
    );

    let _ = fs::remove_dir_all(&users_root);
    server.shutdown();
}

#[test]
fn refuses_to_remove_the_connection_of_navigraph_without_an_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "POST",
        "/efbx/navigraph/disconnect",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 500);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("disconnect_failed"));

    server.shutdown();
}

#[test]
fn refuses_the_wrong_method_of_the_routes_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original registers the session only for the method `GET`, so the
    // access policy denies the request before the switch of the connector
    // answers it.
    let response = http_request(
        server.local_addr,
        "POST",
        "/efbx/navigraph/session",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 403);
    assert_eq!(
        response.header("x-efbx-access-error"),
        Some("page_not_allowed")
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/navigraph/disconnect",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 403);
    assert_eq!(
        response.header("x-efbx-access-error"),
        Some("page_not_allowed")
    );

    for path in ["/efbx/navigraph/auth", "/efbx/navigraph/refresh"] {
        let response = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
        assert_eq!(response.status, 403, "the route {path}");
        assert_eq!(
            response.header("x-efbx-access-error"),
            Some("page_not_allowed")
        );
    }

    server.shutdown();
}

#[test]
fn connects_navigraph_with_the_device() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));

    let service = MockNavigraph::start(vec![(
        200,
        r#"{"status":"approved","access_token":"access","refresh_token":"refresh","token_type":"Bearer","expires_in":"3600"}"#
            .to_owned(),
    )]);
    server.set_navigraph_origin(Some(format!("http://{}/php/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/navigraph/auth",
        &[("X-EFBX-Access", &token)],
        b"action=start",
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["connected"], serde_json::json!(true));
    assert_eq!(body["refresh_token_available"], serde_json::json!(true));
    assert_eq!(body["access_token"], serde_json::json!("access"));
    assert_eq!(body["token_type"], serde_json::json!("Bearer"));
    assert_eq!(body["expires_in"], serde_json::json!("3600"));
    // The original hides the token of the renewal from the frontend.
    assert!(body.get("refresh_token").is_none());

    // The original hands the body of the request to the service.
    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /php/simbriefDeviceAuth.php"));
    assert!(requests[0].contains("action=start"));

    // The original keeps the tokens of the connection in the folder of the
    // account.
    let stored = fs::read_to_string(users_root.join("12345").join("Navigraph.json"))
        .expect("the credentials of the account");
    let stored: serde_json::Value = serde_json::from_str(&stored).expect("valid credentials");
    assert_eq!(stored["ownerUserId"], serde_json::json!("12345"));
    assert_eq!(stored["simbrief_access_token"], serde_json::json!("access"));
    assert_eq!(
        stored["simbrief_refresh_token"],
        serde_json::json!("refresh")
    );

    let _ = fs::remove_dir_all(&users_root);
    server.shutdown();
}

#[test]
fn refuses_the_wrong_action_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockNavigraph::start(vec![(200, r#"{"status":"pending"}"#.to_owned())]);
    server.set_navigraph_origin(Some(format!("http://{}/php/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/navigraph/auth",
        &[("X-EFBX-Access", &token)],
        b"action=unknown",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_action"));

    // The original refuses the request before it asks the service.
    assert!(service.requests().is_empty());

    server.shutdown();
}

#[test]
fn reports_the_unavailable_service_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The test disables the service of efbX, so the route reports that the
    // service is unavailable.
    server.set_navigraph_origin(None);
    let response = http_post(
        server.local_addr,
        "/efbx/navigraph/auth",
        &[("X-EFBX-Access", &token)],
        b"action=start",
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("auth_unavailable"));

    server.shutdown();
}

#[test]
fn reports_the_invalid_answer_of_the_service_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));

    let service = MockNavigraph::start(vec![(200, "not a document of JSON".to_owned())]);
    server.set_navigraph_origin(Some(format!("http://{}/php/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/navigraph/auth",
        &[("X-EFBX-Access", &token)],
        b"action=poll",
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_auth_response"));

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

#[test]
fn renews_the_token_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));
    write_navigraph_credentials(&users_root, "12345", "12345");

    let service = MockNavigraph::start(vec![(
        200,
        r#"{"access_token":"access2","refresh_token":"refresh2","token_type":"Bearer","expires_in":"7200"}"#
            .to_owned(),
    )]);
    server.set_navigraph_origin(Some(format!("http://{}/php/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/navigraph/refresh",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["connected"], serde_json::json!(true));
    assert_eq!(body["refresh_token_available"], serde_json::json!(true));
    assert_eq!(body["access_token"], serde_json::json!("access2"));
    assert_eq!(body["expires_in"], serde_json::json!("7200"));
    assert!(body.get("refresh_token").is_none());

    // The original hands the token of the renewal to the service.
    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /php/refreshAccessToken.php"));
    assert!(requests[0].contains("refreshToken=refresh"));

    let stored =
        fs::read_to_string(users_root.join("12345").join("Navigraph.json")).expect("the tokens");
    let stored: serde_json::Value = serde_json::from_str(&stored).expect("valid credentials");
    assert_eq!(
        stored["simbrief_access_token"],
        serde_json::json!("access2")
    );
    assert_eq!(
        stored["simbrief_refresh_token"],
        serde_json::json!("refresh2")
    );

    let _ = fs::remove_dir_all(&users_root);
    server.shutdown();
}

#[test]
fn refuses_the_renewal_of_navigraph_without_a_connection() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockNavigraph::start(vec![(200, r#"{"access_token":"access2"}"#.to_owned())]);
    server.set_navigraph_origin(Some(format!("http://{}/php/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/navigraph/refresh",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("not_connected"));

    // The original refuses the request before it asks the service.
    assert!(service.requests().is_empty());

    server.shutdown();
}

#[test]
fn reports_the_refusal_of_the_service_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));
    write_navigraph_credentials(&users_root, "12345", "12345");

    let service = MockNavigraph::start(vec![(
        401,
        r#"{"error":"invalid_grant","refresh_token":"refresh2"}"#.to_owned(),
    )]);
    server.set_navigraph_origin(Some(format!("http://{}/php/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/navigraph/refresh",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_grant"));
    // The original hides the token of the renewal from the frontend.
    assert!(body.get("refresh_token").is_none());

    let _ = fs::remove_dir_all(&users_root);
    server.shutdown();
}

#[test]
fn reports_the_invalid_answer_of_the_renewal_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));
    write_navigraph_credentials(&users_root, "12345", "12345");

    let service = MockNavigraph::start(vec![(200, "not a document of JSON".to_owned())]);
    server.set_navigraph_origin(Some(format!("http://{}/php/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/navigraph/refresh",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_refresh_response"));

    let _ = fs::remove_dir_all(&users_root);
    server.shutdown();
}

#[test]
fn reports_the_unavailable_service_of_the_renewal_of_navigraph() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let users_root = test_app_data();
    server.set_oauth_user_data_root(Some(users_root.clone()));
    write_navigraph_credentials(&users_root, "12345", "12345");

    // The test disables the service of efbX, so the route reports that the
    // service is unavailable.
    server.set_navigraph_origin(None);
    let response = http_post(
        server.local_addr,
        "/efbx/navigraph/refresh",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("refresh_unavailable"));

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
fn publishes_the_catalogue_of_the_screenshots() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    write_screenshot(
        &app_data.join("Screenshots"),
        "MSFS_20261214_101500_123.jpg",
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/screenshots/get",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    // The original describes a picture that the account does not know with
    // empty fields.
    assert_eq!(
        body["MSFS_20261214_101500_123"]["Timestamp"],
        serde_json::Value::Null
    );
    assert_eq!(
        body["MSFS_20261214_101500_123"]["Aircraft"],
        serde_json::Value::Null
    );
    assert_eq!(
        body["MSFS_20261214_101500_123"]["SimZuluTime"],
        serde_json::Value::Null
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn publishes_the_compact_catalogue_of_the_screenshots() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    write_screenshot(
        &app_data.join("Screenshots"),
        "MSFS_20261214_101500_123.jpg",
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/screenshots/get?compact=1",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("private, no-cache"));
    assert!(response.header("etag").is_some());
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["version"], serde_json::json!(1));
    assert_eq!(
        body["items"]["MSFS_20261214_101500_123"]["Aircraft"],
        serde_json::json!("Unknown")
    );
    assert!(body["items"]["MSFS_20261214_101500_123"]["ThumbnailVersion"].is_string());
    // The compact catalogue does not carry the picture of the screenshot.
    assert!(body["items"]["MSFS_20261214_101500_123"]["Image"].is_null());

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn serves_the_picture_of_a_screenshot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    write_screenshot(
        &app_data.join("Screenshots"),
        "MSFS_20261214_101500_123.jpg",
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/screenshots/render?id=MSFS_20261214_101500_123",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["mimeType"], serde_json::json!("image/png"));
    assert!(body["image"].as_str().expect("the picture").len() > 16);

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn serves_the_picture_of_a_screenshot_as_a_document() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let path = write_screenshot(
        &app_data.join("Screenshots"),
        "MSFS_20261214_101500_123.jpg",
    );
    let expected = fs::read(&path).expect("read the picture of the screenshot");

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/screenshots/render?id=MSFS_20261214_101500_123&raw=1",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("image/jpeg"));
    assert_eq!(response.header("cache-control"), Some("private, no-cache"));
    assert!(response.header("etag").is_some());
    assert_eq!(response.body, expected);

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn serves_the_thumbnail_of_a_screenshot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    write_screenshot(
        &app_data.join("Screenshots"),
        "MSFS_20261214_101500_123.jpg",
    );

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/screenshots/render?id=MSFS_20261214_101500_123&thumb=1",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("image/jpeg"));
    assert!(!response.body.is_empty());
    // The thumbnail of a picture of 64 pixels keeps the width of 64 pixels.
    let thumbnail = image::load_from_memory(&response.body).expect("the thumbnail");
    assert_eq!(thumbnail.width(), 64);
    assert_eq!(thumbnail.height(), 48);

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_picture_of_a_screenshot_that_does_not_exist() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/screenshots/render?id=missing",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 404);
    assert_eq!(response.body, b"Screenshot not found.");

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/screenshots/render?id=missing&raw=1",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 404);

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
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
fn saves_the_picture_that_the_pilot_edited() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    write_screenshot(
        &app_data.join("Screenshots"),
        "MSFS_20261214_101500_123.jpg",
    );

    let picture = image::RgbImage::from_fn(32, 16, |x, y| {
        image::Rgb([(x * 8) as u8, (y * 16) as u8, 64])
    });
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(picture)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("the picture of the pilot");
    let payload = serde_json::json!({
        "id": "MSFS_20261214_101500_123",
        "dataUrl": format!("data:image/png;base64,{}", BASE64.encode(&bytes)),
    });

    let response = http_post(
        server.local_addr,
        "/efbx/screenshots/save",
        &[("X-EFBX-Access", &token)],
        payload.to_string().as_bytes(),
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["saved"], serde_json::json!(true));
    let file = body["file"].as_str().expect("the name of the picture");
    assert!(file.starts_with("MSFS_20261214_101500_123_edit_"), "{file}");
    assert!(file.ends_with(".jpg"), "{file}");
    assert!(app_data.join("Screenshots").join(file).is_file());

    // The original keeps the metadata of the picture in the file
    // `metadata.json`.
    let metadata: serde_json::Value = serde_json::from_slice(
        &fs::read(app_data.join("Screenshots").join("metadata.json")).expect("the metadata"),
    )
    .expect("valid metadata");
    let key = file.trim_end_matches(".jpg");
    assert!(metadata[key]["Image"].is_string());

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_picture_that_the_pilot_edited_without_a_name() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));

    let response = http_post(
        server.local_addr,
        "/efbx/screenshots/save",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"","dataUrl":""}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["saved"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("Missing 'id' or 'dataUrl'.")
    );

    let response = http_post(
        server.local_addr,
        "/efbx/screenshots/save",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"../escape","dataUrl":"data:image/png;base64,aGk="}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["error"], serde_json::json!("Invalid screenshot id."));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn removes_the_picture_of_a_screenshot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let path = write_screenshot(
        &app_data.join("Screenshots"),
        "MSFS_20261214_101500_123.jpg",
    );
    fs::write(
        app_data.join("Screenshots").join("metadata.json"),
        br#"{"MSFS_20261214_101500_123":{"Aircraft":"Unknown"}}"#,
    )
    .expect("the metadata of the screenshots");

    let response = http_post(
        server.local_addr,
        "/efbx/screenshots/delete",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"MSFS_20261214_101500_123"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["fileDeleted"], serde_json::json!(true));
    assert_eq!(body["metadataRemoved"], serde_json::json!(true));
    assert!(!path.exists());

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

#[test]
fn publishes_the_state_of_the_turnaround() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/turnaround/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    // The original names the phase of the turnaround in upper case.
    assert!(body["phase"].is_string(), "{body}");
    assert!(body["revision"].is_i64(), "{body}");
    assert!(body["phaseSinceUtc"].is_string(), "{body}");
    assert!(body["actions"]["left"]["id"].is_string(), "{body}");
    assert!(body["actions"]["right"]["id"].is_string(), "{body}");

    // The original counts the changes of the state of the turnaround.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/turnaround/status",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["revision"], serde_json::json!(1));

    server.shutdown();
}

#[test]
fn publishes_the_state_of_the_disembarkation() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/disembarkation/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    // The original publishes an empty offer when no arrival waits for its
    // disembarkation.
    assert_eq!(body["id"], serde_json::json!(""));
    assert_eq!(body["phase"], serde_json::json!("idle"));
    assert_eq!(body["method"], serde_json::json!(""));
    assert_eq!(body["error"], serde_json::json!(""));
    assert_eq!(body["securePhase"], serde_json::json!("not_available"));
    assert_eq!(body["secureError"], serde_json::json!(""));

    server.shutdown();
}

#[test]
fn refuses_the_disembarkation_of_an_unsupported_aircraft() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/disembarkation/start",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"flight-1","method":"msfs_instant"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["code"],
        serde_json::json!("disembarkation_start_failed")
    );
    assert_eq!(
        body["error"],
        serde_json::json!(
            "This aircraft is not supported by eBrief, or its aircraft folder has not been identified yet."
        )
    );
    assert_eq!(body["status"]["phase"], serde_json::json!("idle"));

    server.shutdown();
}

#[test]
fn refuses_the_disembarkation_with_an_unknown_method() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "ini-a220");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/disembarkation/start",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"flight-1","method":"telepathy"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("Choose GSX or MSFS Instant to commence disembarkation.")
    );

    server.shutdown();
}

#[test]
fn refuses_the_disembarkation_without_a_current_arrival() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "ini-a220");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/disembarkation/start",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"flight-1","method":"msfs_instant"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("This arrival is no longer current.")
    );
    assert_eq!(body["status"]["phase"], serde_json::json!("idle"));

    server.shutdown();
}

#[test]
fn refuses_the_disembarkation_of_an_aircraft_that_moves() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "ini-a220");
    let token = shell_token(&server);
    server.offer_disembarkation("flight-1", None, "Adapter Aircraft");

    let mut state = server.sim_state();
    state.location.ground_speed = 3.0;
    server.publish_sim_state(state);

    let response = http_post(
        server.local_addr,
        "/efbx/disembarkation/start",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"flight-1","method":"msfs_instant"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("The aircraft is moving (3.0 kt).")
    );

    server.shutdown();
}

#[test]
fn completes_the_disembarkation_of_msfs_instant() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "ini-a220");
    let token = shell_token(&server);
    server.offer_disembarkation("flight-1", None, "Adapter Aircraft");

    // The original publishes the offer of the arrival beside the state of
    // the turnaround.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/disembarkation/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["id"], serde_json::json!("flight-1"));
    assert_eq!(body["phase"], serde_json::json!("offered"));
    assert_eq!(body["method"], serde_json::json!(""));
    assert_eq!(body["securePhase"], serde_json::json!("not_requested"));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/turnaround/status",
        &[("X-EFBX-Access", &token)],
    );
    let status: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(status["phase"], serde_json::json!("ARRIVAL_READY"));
    assert_eq!(
        status["actions"]["right"]["id"],
        serde_json::json!("disembarkation.start")
    );

    // The instant disembarkation clears the payload of the aircraft.
    let response = http_post(
        server.local_addr,
        "/efbx/disembarkation/start",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"flight-1","method":"msfs_instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["id"], serde_json::json!("flight-1"));
    assert_eq!(body["phase"], serde_json::json!("completed"));
    assert_eq!(body["error"], serde_json::json!(""));
    assert_eq!(
        aircraft
            .written_payload
            .lock()
            .map(|payload| payload.len())
            .unwrap_or_default(),
        2
    );

    // The original waits for the cleanup of the aircraft.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/turnaround/status",
        &[("X-EFBX-Access", &token)],
    );
    let status: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(status["phase"], serde_json::json!("ARRIVAL_CLEANUP"));

    server.shutdown();
}

#[test]
fn refuses_the_completion_without_a_current_arrival() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "ini-a220");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/disembarkation/complete",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"flight-1"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("This arrival is no longer current.")
    );

    server.shutdown();
}

#[test]
fn refuses_the_completion_of_an_arrival_that_does_not_deboard() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "ini-a220");
    let token = shell_token(&server);
    server.offer_disembarkation("flight-1", None, "Adapter Aircraft");

    let response = http_post(
        server.local_addr,
        "/efbx/disembarkation/complete",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"flight-1"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("GSX deboarding is not currently active.")
    );

    server.shutdown();
}

#[test]
fn refuses_the_security_of_the_aircraft_without_a_current_arrival() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "ini-a220");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/disembarkation/secure-aircraft",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"flight-1"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("This completed disembarkation is no longer current.")
    );

    server.shutdown();
}

#[test]
fn refuses_the_turnaround_action_of_a_changed_state() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/turnaround/action",
        &[("X-EFBX-Access", &token)],
        br#"{"revision":9999,"action":"order"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("turnaround_state_changed"));
    assert!(body["status"]["phase"].is_string(), "{body}");

    server.shutdown();
}

#[test]
fn refuses_the_turnaround_action_that_the_connector_does_not_offer() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/turnaround/status",
        &[("X-EFBX-Access", &token)],
    );
    let status: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    let revision = status["revision"]
        .as_i64()
        .expect("a revision of the state");

    let response = http_post(
        server.local_addr,
        "/efbx/turnaround/action",
        &[("X-EFBX-Access", &token)],
        format!(r#"{{"revision":{revision},"action":"nonsense"}}"#).as_bytes(),
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("turnaround_action_unavailable")
    );

    server.shutdown();
}

#[test]
fn accepts_the_order_of_the_turnaround() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/turnaround/status",
        &[("X-EFBX-Access", &token)],
    );
    let status: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    let revision = status["revision"]
        .as_i64()
        .expect("a revision of the state");
    // The original accepts the action of one of the buttons that it offers
    // and that it enables.
    let action = ["left", "right"]
        .iter()
        .find_map(|side| {
            let button = &status["actions"][side];
            if button["enabled"] == serde_json::json!(true) {
                button["id"].as_str().map(str::to_owned)
            } else {
                None
            }
        })
        .expect("an enabled button of the turnaround");

    let response = http_post(
        server.local_addr,
        "/efbx/turnaround/action",
        &[("X-EFBX-Access", &token)],
        format!(r#"{{"revision":{revision},"action":"{action}"}}"#).as_bytes(),
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["authorised"], serde_json::json!(true));
    assert!(body["status"]["phase"].is_string(), "{body}");

    server.shutdown();
}

#[test]
fn declines_the_cleanup_of_the_arrival() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "ini-a220");
    let token = shell_token(&server);
    server.offer_disembarkation("flight-1", None, "Adapter Aircraft");

    let response = http_post(
        server.local_addr,
        "/efbx/disembarkation/start",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"flight-1","method":"msfs_instant"}"#,
    );
    assert_eq!(response.status, 200);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/turnaround/status",
        &[("X-EFBX-Access", &token)],
    );
    let status: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(status["phase"], serde_json::json!("ARRIVAL_CLEANUP"));
    let revision = status["revision"]
        .as_i64()
        .expect("a revision of the state");

    // The original accepts the decision of the cleanup of the arrival while
    // the arrival waits for it.
    let response = http_post(
        server.local_addr,
        "/efbx/turnaround/action",
        &[("X-EFBX-Access", &token)],
        format!(r#"{{"revision":{revision},"action":"arrival.cleanup.decline"}}"#).as_bytes(),
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["authorised"], serde_json::json!(true));
    assert_eq!(
        body["status"]["disembarkation"]["securePhase"],
        serde_json::json!("declined")
    );

    server.shutdown();
}

#[test]
fn forgets_the_offer_of_the_disembarkation_when_the_aircraft_moves() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "ini-a220");
    let token = shell_token(&server);
    server.offer_disembarkation("flight-1", None, "Adapter Aircraft");

    let mut state = server.sim_state();
    state.location.ground_speed = 4.0;
    server.publish_sim_state(state);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/disembarkation/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["id"], serde_json::json!(""));
    assert_eq!(body["phase"], serde_json::json!("idle"));
    assert_eq!(body["securePhase"], serde_json::json!("not_available"));

    server.shutdown();
}

#[test]
fn refuses_the_state_of_the_jetway_without_the_simulator() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/msfs/jetway",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 503);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["available"], serde_json::json!(false));
    assert_eq!(body["canToggle"], serde_json::json!(false));
    assert_eq!(body["state"], serde_json::json!("unavailable"));
    assert_eq!(body["reason"], serde_json::json!("simulator_not_connected"));

    server.shutdown();
}

#[test]
fn refuses_the_command_of_the_jetway_without_a_direction() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/msfs/jetway",
        &[("X-EFBX-Access", &token)],
        br#"{"direction":"move"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("invalid_direction"));
    assert_eq!(
        body["message"],
        serde_json::json!("direction must be either attach or detach")
    );

    server.shutdown();
}

#[test]
fn refuses_the_command_of_the_jetway_without_the_simulator() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/msfs/jetway",
        &[("X-EFBX-Access", &token)],
        br#"{"direction":"attach"}"#,
    );
    assert_eq!(response.status, 503);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["available"], serde_json::json!(false));
    assert_eq!(body["requestedDirection"], serde_json::json!("attach"));
    assert_eq!(body["toggled"], serde_json::json!(false));
    assert_eq!(body["reason"], serde_json::json!("simulator_not_connected"));

    server.shutdown();
}

/// The parking of the stand that the tests use.
fn jetway_parking() -> openefb_server::NativeParking {
    openefb_server::NativeParking {
        facility_index: 7,
        parking_type: 10,
        name: 12,
        suffix: 0,
        number: 42,
        heading: 90.0,
        radius_meters: 15.5,
        latitude: 51.4706,
        longitude: -0.4619,
        gsx_name: "Gate A 42".to_owned(),
    }
}

/// The jetway of the stand that the tests use.
fn jetway_of_the_stand(status: i32) -> openefb_server::NativeJetway {
    openefb_server::NativeJetway {
        airport_icao: "EGLL".to_owned(),
        parking_index: 7,
        latitude: 51.4706,
        longitude: -0.4619,
        altitude: 120.0,
        pitch: 0.0,
        bank: 0.0,
        heading: 270.0,
        status,
        door: 2,
        exit_door_relative_x: 0.5,
        exit_door_relative_y: 1.5,
        exit_door_relative_z: 2.5,
        jetway_object_id: 99,
        attached_object_id: 100,
    }
}

/// Starts a server with an aircraft that stands at the gate of an airport.
fn start_with_jetway_aircraft(
    frontend: &TestFrontend,
) -> (openefb_server::ServerHandle, Arc<FakeAircraft>) {
    let (server, aircraft) = start_with_fake_aircraft(frontend);
    server.set_airport_lookup(vec![openefb_server::AirportLookupItem {
        ident: "EGLL".to_owned(),
        iata_code: Some("LHR".to_owned()),
        name: Some("London Heathrow Airport".to_owned()),
        municipality: Some("London".to_owned()),
        iso_country: Some("GB".to_owned()),
        iso_region: Some("ENG".to_owned()),
        airport_type: Some("large_airport".to_owned()),
        latitude_deg: 51.4706,
        longitude_deg: -0.4619,
    }]);

    let mut state = SimState {
        connected: true,
        running: true,
        title: Some("Test Aircraft".to_owned()),
        aircraft_folder: Some("test-aircraft".to_owned()),
        ..SimState::default()
    };
    state.location.on_ground = true;
    state.location.latitude = 51.4706;
    state.location.longitude = -0.4619;
    state.location.ground_speed = 0.0;
    server.publish_sim_state(state);
    (server, aircraft)
}

#[test]
fn publishes_the_state_of_the_native_jetway() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_jetway_aircraft(&frontend);
    aircraft.set_native_parkings(vec![jetway_parking()]);
    aircraft.set_native_jetways(vec![jetway_of_the_stand(7)]);
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/msfs/jetway",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["available"], serde_json::json!(true));
    assert_eq!(body["canToggle"], serde_json::json!(true));
    assert_eq!(body["inMotion"], serde_json::json!(false));
    assert_eq!(body["state"], serde_json::json!("attached"));
    assert_eq!(body["phase"], serde_json::json!("fully_attached"));
    assert_eq!(body["statusCode"], serde_json::json!(7));
    assert_eq!(body["airportIcao"], serde_json::json!("EGLL"));
    assert_eq!(body["parking"]["index"], serde_json::json!(7));
    assert_eq!(body["parking"]["name"], serde_json::json!("Gate A 42"));
    assert_eq!(body["jetway"]["door"], serde_json::json!(2));
    assert_eq!(body["jetway"]["objectId"], serde_json::json!(99));

    server.shutdown();
}

#[test]
fn reports_that_the_stand_has_no_jetway() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_jetway_aircraft(&frontend);
    aircraft.set_native_parkings(vec![jetway_parking()]);
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/msfs/jetway",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["available"], serde_json::json!(false));
    assert_eq!(body["state"], serde_json::json!("unavailable"));
    assert_eq!(
        body["reason"],
        serde_json::json!("no_jetway_at_current_parking")
    );

    server.shutdown();
}

#[test]
fn moves_the_native_jetway_of_the_stand() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_jetway_aircraft(&frontend);
    aircraft.set_native_parkings(vec![jetway_parking()]);
    aircraft.set_native_jetways(vec![jetway_of_the_stand(7)]);
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/msfs/jetway",
        &[("X-EFBX-Access", &token)],
        br#"{"direction":"detach"}"#,
    );
    assert_eq!(response.status, 202);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["toggled"], serde_json::json!(true));
    assert_eq!(body["reason"], serde_json::json!("toggle_requested"));
    assert_eq!(body["requestedDirection"], serde_json::json!("detach"));
    assert_eq!(aircraft.jetway_toggles(), 1);

    server.shutdown();
}

#[test]
fn refuses_to_move_the_jetway_of_an_attached_stand() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_jetway_aircraft(&frontend);
    aircraft.set_native_parkings(vec![jetway_parking()]);
    aircraft.set_native_jetways(vec![jetway_of_the_stand(7)]);
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/msfs/jetway",
        &[("X-EFBX-Access", &token)],
        br#"{"direction":"attach"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["toggled"], serde_json::json!(false));
    assert_eq!(
        body["reason"],
        serde_json::json!("already_in_requested_state")
    );
    assert_eq!(aircraft.jetway_toggles(), 0);

    server.shutdown();
}

#[test]
fn reports_the_movement_of_the_native_jetway() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_jetway_aircraft(&frontend);
    aircraft.set_native_parkings(vec![jetway_parking()]);
    aircraft.set_native_jetways(vec![jetway_of_the_stand(2)]);
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/msfs/jetway",
        &[("X-EFBX-Access", &token)],
        br#"{"direction":"attach"}"#,
    );
    assert_eq!(response.status, 202);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["toggled"], serde_json::json!(false));
    assert_eq!(
        body["reason"],
        serde_json::json!("already_moving_toward_requested_state")
    );
    assert_eq!(body["inMotion"], serde_json::json!(true));

    let response = http_post(
        server.local_addr,
        "/efbx/msfs/jetway",
        &[("X-EFBX-Access", &token)],
        br#"{"direction":"detach"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["toggled"], serde_json::json!(false));
    assert_eq!(
        body["reason"],
        serde_json::json!("moving_opposite_direction")
    );

    server.shutdown();
}

#[test]
fn refuses_to_move_the_jetway_of_an_aircraft_that_moves() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_jetway_aircraft(&frontend);
    aircraft.set_native_parkings(vec![jetway_parking()]);
    aircraft.set_native_jetways(vec![jetway_of_the_stand(7)]);

    let mut state = SimState {
        connected: true,
        running: true,
        title: Some("Test Aircraft".to_owned()),
        aircraft_folder: Some("test-aircraft".to_owned()),
        ..SimState::default()
    };
    state.location.on_ground = true;
    state.location.latitude = 51.4706;
    state.location.longitude = -0.4619;
    state.location.ground_speed = 4.0;
    server.publish_sim_state(state);
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/msfs/jetway",
        &[("X-EFBX-Access", &token)],
        br#"{"direction":"detach"}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["toggled"], serde_json::json!(false));
    assert_eq!(body["reason"], serde_json::json!("aircraft_moving"));
    assert_eq!(body["canToggle"], serde_json::json!(false));
    assert_eq!(aircraft.jetway_toggles(), 0);

    server.shutdown();
}

/// The key of the encrypted database of the WF2024 application.
const WF2024_DATABASE_KEY: &str = "LsX/kKWOh5ZZ+lQPHIBeNYmZqFC8qtPEmGj6oRikaiQ=";

/// Builds the encrypted database of the WF2024 application.
///
/// The original keeps the database of the application in the folder `Data` of
/// its installation and encrypts it with AES in the mode of the blocks.
fn encrypted_wf2024_database() -> Vec<u8> {
    let mut connection = rusqlite::Connection::open_in_memory().expect("a database");
    connection
        .execute_batch(
            "CREATE TABLE aircraft (
                registration_key TEXT PRIMARY KEY,
                reg_no TEXT NOT NULL,
                manufacturer_icao TEXT,
                model TEXT,
                registered_date TEXT,
                serial_no TEXT,
                aircraft_icao TEXT
            ) WITHOUT ROWID;
            CREATE TABLE resources (
                resource_key TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                etag TEXT NOT NULL
            ) WITHOUT ROWID;",
        )
        .expect("the tables of the database");
    connection
        .execute(
            "INSERT INTO aircraft VALUES ('GABCD', 'G-ABCD', 'AIRBUS', 'A320', NULL, '1234', 'A320')",
            [],
        )
        .expect("an aircraft");
    connection
        .execute(
            "INSERT INTO resources VALUES ('fir', '{\"fir\":[]}', 'abc123')",
            [],
        )
        .expect("a document");

    let data = connection
        .serialize(rusqlite::MAIN_DB)
        .expect("the database");
    let database = match data {
        rusqlite::serialize::Data::Owned(data) => data.to_vec(),
        rusqlite::serialize::Data::Shared(data) => data.to_vec(),
    };

    let key = BASE64
        .decode(WF2024_DATABASE_KEY)
        .expect("the key of the database");
    let iv = [3_u8; 16];
    let mut buffer = vec![0_u8; database.len() + 16];
    buffer[..database.len()].copy_from_slice(&database);
    let encryptor = cbc::Encryptor::<aes::Aes256>::new_from_slices(&key, &iv)
        .expect("valid AES-256 key and IV");
    let encrypted = encryptor
        .encrypt_padded_mut::<Pkcs7>(&mut buffer, database.len())
        .expect("encrypt the database of the test");

    let mut asset = iv.to_vec();
    asset.extend_from_slice(encrypted);
    asset
}

/// Starts a server with the database of the WF2024 application.
///
/// The original reads the database out of the folder `Data` that stands next
/// to the folder of the frontend.
fn start_with_wf2024_database() -> (openefb_server::ServerHandle, TestFrontend) {
    let frontend = TestFrontend::create();
    fs::create_dir_all(frontend.base.join("Data")).expect("create the data folder of the test");
    fs::write(
        frontend.base.join("Data").join("wf.dat"),
        encrypted_wf2024_database(),
    )
    .expect("write the database of the test");

    let server = frontend.start();
    (server, frontend)
}

#[test]
fn serves_the_documents_of_the_wf2024_application() {
    let (mut server, _frontend) = start_with_wf2024_database();
    let token = shell_token(&server);

    let document = http_request(
        server.local_addr,
        "GET",
        "/efbx/wf2024/data/fir",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(document.status, 200);
    assert_eq!(
        document.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(
        document.header("cache-control"),
        Some("no-cache, must-revalidate")
    );
    assert_eq!(document.header("etag"), Some("\"abc123\""));
    assert_eq!(String::from_utf8_lossy(&document.body), "{\"fir\":[]}");

    let unchanged = http_request(
        server.local_addr,
        "GET",
        "/efbx/wf2024/data/fir",
        &[("X-EFBX-Access", &token), ("If-None-Match", "\"abc123\"")],
    );
    assert_eq!(unchanged.status, 304);
    assert!(unchanged.body.is_empty());

    let missing = http_request(
        server.local_addr,
        "GET",
        "/efbx/wf2024/data/missing",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(missing.status, 404);
    let body: serde_json::Value = serde_json::from_slice(&missing.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("not_found"));

    // The original answers the request of the headers of a document without
    // the body of the document.
    let head = http_request(
        server.local_addr,
        "HEAD",
        "/efbx/wf2024/data/fir",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(head.status, 200);
    assert_eq!(head.header("etag"), Some("\"abc123\""));
    assert!(head.body.is_empty());

    server.shutdown();
}

#[test]
fn serves_the_aircraft_of_the_wf2024_application() {
    let (mut server, _frontend) = start_with_wf2024_database();
    let token = shell_token(&server);

    let aircraft = http_request(
        server.local_addr,
        "GET",
        "/efbx/wf2024/aircraft?registration=G-ABCD",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(aircraft.status, 200);
    assert_eq!(
        aircraft.header("cache-control"),
        Some("public, max-age=86400")
    );
    let body: serde_json::Value = serde_json::from_slice(&aircraft.body).expect("valid JSON");
    assert_eq!(body["regNo"], serde_json::json!("G-ABCD"));
    assert_eq!(body["manufacturerIcao"], serde_json::json!("AIRBUS"));
    assert_eq!(body["model"], serde_json::json!("A320"));
    assert_eq!(body["registeredDate"], serde_json::Value::Null);
    assert_eq!(body["serialNo"], serde_json::json!("1234"));
    assert_eq!(body["aircraftIcao"], serde_json::json!("A320"));
    assert_eq!(body["source"], serde_json::json!("local"));

    let invalid = http_request(
        server.local_addr,
        "GET",
        "/efbx/wf2024/aircraft?registration=",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(invalid.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&invalid.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("A valid aircraft registration is required.")
    );

    server.shutdown();
}

#[test]
fn reports_the_database_of_the_wf2024_application_that_is_not_installed() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    // The database of the installation of efbX may stand on the machine of
    // the test, so the test names a database that does not exist.
    server.set_wf2024_asset_path(Some(frontend.base.join("Data").join("missing-wf.dat")));
    let token = shell_token(&server);

    let document = http_request(
        server.local_addr,
        "GET",
        "/efbx/wf2024/data/fir",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(document.status, 503);
    let body: serde_json::Value = serde_json::from_slice(&document.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("wf2024_data_not_installed")
    );

    server.shutdown();
}

/// The mock of the service that holds the history of VATSIM.
///
/// The mock publishes the manifest of the history and the pieces that the
/// manifest names.
struct MockVatsimHistory {
    address: SocketAddr,
    manifest: String,
    chunk: Vec<u8>,
}

impl MockVatsimHistory {
    fn start(manifest: String, chunk: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock service");
        let address = listener.local_addr().expect("mock service address");

        let served_manifest = manifest.clone();
        let served_chunk = chunk.clone();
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
            let request = String::from_utf8_lossy(&request).into_owned();
            let response = if request.contains("/manifest.json") {
                let body = served_manifest.as_bytes();
                let mut response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                response.extend_from_slice(body);
                response
            } else {
                let mut response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    served_chunk.len()
                )
                .into_bytes();
                response.extend_from_slice(&served_chunk);
                response
            };
            let _ = stream.write_all(&response);
        });

        Self {
            address,
            manifest,
            chunk,
        }
    }

    /// The address of the service.
    fn origin(&self) -> String {
        format!("http://{}/history/v1/", self.address)
    }

    /// The manifest of the history.
    fn manifest(&self) -> &str {
        &self.manifest
    }

    /// The compressed piece of the history.
    fn chunk(&self) -> &[u8] {
        &self.chunk
    }
}

/// Decodes the body of an answer that uses the chunked transfer.
fn decode_chunked(body: &[u8]) -> Vec<u8> {
    let mut decoded = Vec::new();
    let mut rest = body;
    while let Some(position) = rest.windows(2).position(|window| window == b"\r\n") {
        let size = usize::from_str_radix(String::from_utf8_lossy(&rest[..position]).trim(), 16)
            .unwrap_or(0);
        if size == 0 {
            break;
        }
        let start = position + 2;
        let end = start + size;
        if end > rest.len() {
            break;
        }
        decoded.extend_from_slice(&rest[start..end]);
        rest = &rest[(end + 2).min(rest.len())..];
    }
    decoded
}

/// The name of a piece of the history and its digest.
fn vatsim_history_chunk() -> (String, Vec<u8>, Vec<u8>) {
    let plain = br#"[{"first":1,"last":2}]"#.to_vec();
    let digest = Sha256::digest(&plain);
    let hex = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let name = format!("1-{hex}.json");

    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&plain).expect("compress the piece");
    let compressed = encoder.finish().expect("compress the piece");

    (name, plain, compressed)
}

#[test]
fn serves_the_manifest_of_the_history_of_vatsim() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let (name, _plain, compressed) = vatsim_history_chunk();
    let manifest =
        format!(r#"{{"version":1,"chunks":[{{"path":"chunks/{name}","first":1,"last":2}}]}}"#);
    let service = MockVatsimHistory::start(manifest.clone(), compressed);
    server.set_vatsim_history_origin(Some(service.origin()));
    server.set_vatsim_history_directory(frontend.base.join("history"));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/wf2024/vatsim-history/manifest.json",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("application/json; charset=utf-8")
    );
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(String::from_utf8_lossy(&response.body), service.manifest());

    server.shutdown();
}

#[test]
fn serves_the_pieces_of_the_history_of_vatsim() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let (name, plain, compressed) = vatsim_history_chunk();
    let manifest =
        format!(r#"{{"version":1,"chunks":[{{"path":"chunks/{name}","first":1,"last":2}}]}}"#);
    let service = MockVatsimHistory::start(manifest, compressed);
    server.set_vatsim_history_origin(Some(service.origin()));
    server.set_vatsim_history_directory(frontend.base.join("history"));

    // The original only serves a piece when it knows the manifest that
    // names it.
    let manifest = http_request(
        server.local_addr,
        "GET",
        "/efbx/wf2024/vatsim-history/manifest.json",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(manifest.status, 200);

    let compressed_answer = http_request(
        server.local_addr,
        "GET",
        &format!("/efbx/wf2024/vatsim-history/chunks/{name}"),
        &[("X-EFBX-Access", &token), ("Accept-Encoding", "gzip")],
    );
    assert_eq!(compressed_answer.status, 200);
    assert_eq!(compressed_answer.header("content-encoding"), Some("gzip"));
    assert_eq!(
        compressed_answer.header("cache-control"),
        Some("private, max-age=3600, immutable")
    );
    assert_eq!(compressed_answer.header("vary"), Some("Accept-Encoding"));
    assert_eq!(compressed_answer.body, service.chunk());

    let plain_answer = http_request(
        server.local_addr,
        "GET",
        &format!("/efbx/wf2024/vatsim-history/chunks/{name}"),
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(plain_answer.status, 200);
    assert_eq!(plain_answer.header("content-encoding"), None);
    assert_eq!(decode_chunked(&plain_answer.body), plain);

    let unknown = http_request(
        server.local_addr,
        "GET",
        &format!(
            "/efbx/wf2024/vatsim-history/chunks/1-{}.json",
            "b".repeat(64)
        ),
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(unknown.status, 404);
    let body: serde_json::Value = serde_json::from_slice(&unknown.body).expect("valid JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("vatsim_history_chunk_not_found")
    );

    server.shutdown();
}

#[test]
fn reports_the_history_of_vatsim_that_is_not_configured() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The test disables the service of efbX, so the route reports that the
    // service is unavailable.
    server.set_vatsim_history_origin(None);
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/wf2024/vatsim-history/manifest.json",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 503);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("vatsim_history_unavailable")
    );
    assert_eq!(response.header("cache-control"), Some("no-store"));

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
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}

impl MockFenix {
    /// Starts a service that answers a request with the body of the first
    /// rule that names the request.
    fn start(rules: Vec<(String, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock Fenix service");
        let address = listener.local_addr().expect("mock Fenix service address");
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));

        let recorded = Arc::clone(&requests);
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
            if let Ok(mut recorded) = recorded.lock() {
                recorded.push(text.clone());
            }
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

        Self { address, requests }
    }

    /// The requests that the service received.
    fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .map(|requests| requests.clone())
            .unwrap_or_default()
    }
}

/// The answer of the service of the Fenix aircraft for the settings of the
/// aircraft.
const FENIX_SETTINGS_ANSWER: &str = r#"{"data":{"settings":{"state":{"settings":[
  {"key":"type_code","value":"A321"},
  {"key":"act_count","value":"1"}
]}}}}"#;

#[test]
fn refuses_the_fuel_of_the_ini_adapter_without_an_amount() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "inibuilds-aircraft");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/ini/setfuel",
        &[("X-EFBX-Access", &token)],
        br#"{}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing or invalid 'totalKg'."
    );
    assert!(aircraft.events().is_empty());

    server.shutdown();
}

#[test]
fn refuses_the_fuel_of_the_ini_adapter_without_a_document_of_numbers() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "inibuilds-aircraft");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/ini/setfuel",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg":"heavy"}"#,
    );
    assert_eq!(response.status, 500);
    assert!(String::from_utf8_lossy(&response.body).starts_with("Error: "));
    assert!(aircraft.events().is_empty());

    server.shutdown();
}

#[test]
fn sends_the_event_of_the_fuel_to_the_inibuilds_aircraft() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "inibuilds-aircraft");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/ini/setfuel",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg":1200}"#,
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "INI fuel target set to 1200 kg using route inibuilds_setfuel."
    );

    // The original maps the event of the connector to the event of the
    // simulator and sends it in the group of the iniBuilds aircraft.
    let events = aircraft.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, 1);
    assert_eq!(events[0].1, "INIB.SET_FUEL");
    assert_eq!(events[0].2, 1200);
    assert_eq!(events[0].3, 0);

    server.shutdown();
}

#[test]
fn writes_the_variable_of_the_fuel_to_the_bluebird_aircraft() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "bbs757-aircraft");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/ini/setfuel",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg":1000}"#,
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "INI fuel target set to 1000 kg using route bbs_757_setfuel."
    );

    // The original writes the total fuel of the BlueBird 757 in pounds.
    let variables = aircraft.variables();
    assert_eq!(variables.len(), 1);
    assert_eq!(variables[0].0, "L:BBS_EFBX_SET_TOTAL_FUEL_LBS");
    assert!((variables[0].1 - 1000.0 * 2.204_622_621_85).abs() < 0.000_001);
    assert!(aircraft.events().is_empty());

    server.shutdown();
}

#[test]
fn refuses_the_fuel_of_the_md11_without_a_body() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/tfdi/md11/setfuel",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("empty_body"));

    server.shutdown();
}

#[test]
fn refuses_the_fuel_of_the_md11_without_a_document() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/tfdi/md11/setfuel",
        &[("X-EFBX-Access", &token)],
        br#"not a document"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_json"));

    server.shutdown();
}

#[test]
fn refuses_the_fuel_of_the_md11_that_is_negative() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/tfdi/md11/setfuel",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg":-1}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("missing_or_invalid_fuel"));
    assert_eq!(
        body["detail"],
        serde_json::json!("Send totalKg, finalFuelKg, or fuelKg with a value of 0 or greater.")
    );

    server.shutdown();
}

#[test]
fn refuses_the_capacity_of_the_fuel_without_a_fenix_aircraft() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "inibuilds-aircraft");
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/fenix/fuel/capacity",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 409);
    assert_eq!(
        response.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("fenix_not_detected"));

    server.shutdown();
}

#[test]
fn reports_the_capacity_of_the_fuel_of_the_fenix_aircraft() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix-aircraft");
    let token = shell_token(&server);

    let service = MockFenix::start(vec![(
        "EfbxFenixFuelConfiguration".to_owned(),
        FENIX_SETTINGS_ANSWER.to_owned(),
    )]);
    server.set_fenix_graphql_url(Some(format!("http://{}/graphql", service.address)));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/fenix/fuel/capacity",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["typeCode"], serde_json::json!("A321"));
    assert_eq!(body["actCount"], serde_json::json!(1));
    assert_eq!(body["maxFuelCapacityKg"], serde_json::json!(20_993));
    assert_eq!(
        body["capacitySource"],
        serde_json::json!("fenix_graphql_settings")
    );

    server.shutdown();
}

#[test]
fn refuses_the_capacity_of_the_fuel_without_the_service_of_the_fenix_aircraft() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix-aircraft");
    let token = shell_token(&server);

    // The port talks to a service that does not run.
    server.set_fenix_graphql_url(Some("http://127.0.0.1:1/graphql".to_owned()));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/fenix/fuel/capacity",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 503);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("fenix_fuel_capacity_unavailable")
    );

    server.shutdown();
}

#[test]
fn refuses_the_planned_fuel_of_a_plan_that_changed() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix-aircraft");
    let token = shell_token(&server);

    // The connector holds no plan of SimBrief, so every plan is a plan that
    // changed.
    let response = http_post(
        server.local_addr,
        "/efbx/fenix/fuel/planned",
        &[("X-EFBX-Access", &token)],
        br#"{"requestId":"plan-1","fuelKg":1000}"#,
    );
    assert_eq!(response.status, 409);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("simbrief_plan_changed"));

    server.shutdown();
}

#[test]
fn refuses_the_planned_fuel_that_is_not_a_whole_number_of_kilograms() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix-aircraft");
    let token = shell_token(&server);
    server.set_simbrief_request_id("plan-1");

    let service = MockFenix::start(vec![(
        "EfbxFenixFuelConfiguration".to_owned(),
        FENIX_SETTINGS_ANSWER.to_owned(),
    )]);
    server.set_fenix_graphql_url(Some(format!("http://{}/graphql", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/fenix/fuel/planned",
        &[("X-EFBX-Access", &token)],
        br#"{"requestId":"plan-1","fuelKg":1000.5}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_planned_fuel"));

    server.shutdown();
}

#[test]
fn refuses_the_planned_fuel_that_does_not_fit_in_the_tanks() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix-aircraft");
    let token = shell_token(&server);
    server.set_simbrief_request_id("plan-1");

    let service = MockFenix::start(vec![(
        "EfbxFenixFuelConfiguration".to_owned(),
        FENIX_SETTINGS_ANSWER.to_owned(),
    )]);
    server.set_fenix_graphql_url(Some(format!("http://{}/graphql", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/fenix/fuel/planned",
        &[("X-EFBX-Access", &token)],
        br#"{"requestId":"plan-1","fuelKg":25000}"#,
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("fenix_fuel_over_capacity"));
    assert_eq!(body["maxFuelCapacityKg"], serde_json::json!(20_993));

    server.shutdown();
}

#[test]
fn writes_the_planned_fuel_to_the_fenix_aircraft() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix-aircraft");
    let token = shell_token(&server);
    server.set_simbrief_request_id("plan-1");

    let service = MockFenix::start(vec![
        (
            "EfbxFenixFuelConfiguration".to_owned(),
            FENIX_SETTINGS_ANSWER.to_owned(),
        ),
        (
            "EfbxFenixPlannedFuel".to_owned(),
            r#"{"data":{"dataRef":{"writeInt":true}}}"#.to_owned(),
        ),
        (
            "EfbxFenixFuelTarget".to_owned(),
            r#"{"data":{"dataRef":{"writeFloat":true}}}"#.to_owned(),
        ),
        (
            "planned: dataRef".to_owned(),
            r#"{"data":{"dataRef":{"planned":{"value":1000},"target":{"value":1000}}}}"#.to_owned(),
        ),
    ]);
    server.set_fenix_graphql_url(Some(format!("http://{}/graphql", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/fenix/fuel/planned",
        &[("X-EFBX-Access", &token)],
        br#"{"requestId":"plan-1","fuelKg":1000}"#,
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["requestId"], serde_json::json!("plan-1"));
    assert_eq!(body["fuelKg"], serde_json::json!(1000));
    assert_eq!(body["verified"], serde_json::json!(true));

    // The original writes the planned fuel of the electronic flight bag and
    // the fuel target of the aircraft.
    let requests = service.requests();
    assert!(requests
        .iter()
        .any(|request| request.contains("fenix.efb.ui.plannedFuel")));
    assert!(requests
        .iter()
        .any(|request| request.contains("aircraft.refuel.fuelTarget.kg")));

    server.shutdown();
}

#[test]
fn refuses_the_planned_fuel_of_another_origin() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix-aircraft");
    let token = shell_token(&server);
    server.set_simbrief_request_id("plan-1");

    // The connector refuses every request of another origin before the
    // route sees it, so the check of the route never runs.
    let response = http_post(
        server.local_addr,
        "/efbx/fenix/fuel/planned",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", "http://example.invalid"),
        ],
        br#"{"requestId":"plan-1","fuelKg":1000}"#,
    );
    assert_eq!(response.status, 403);
    assert_eq!(response.header("x-efbx-access-error"), Some("cross_origin"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["error"], serde_json::json!("access_denied"));

    server.shutdown();
}

/// A mock of the service that writes the fuel of the FS Labs aircraft.
struct MockFslabs {
    address: SocketAddr,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}

impl MockFslabs {
    /// Starts a service that answers every request with an empty body.
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock FS Labs service");
        let address = listener.local_addr().expect("mock FS Labs service address");
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));

        let recorded = Arc::clone(&requests);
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
            if let Ok(mut recorded) = recorded.lock() {
                recorded.push(text);
            }
            let response = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(response.as_bytes());
        });

        Self { address, requests }
    }

    /// The requests that the service received.
    fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .map(|requests| requests.clone())
            .unwrap_or_default()
    }
}

#[test]
fn writes_the_fuel_of_the_bluebird_aircraft_with_the_fuel_route() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "bbs757-aircraft");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1000, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["strategy"], serde_json::json!("bbs757TotalFuelLvar"));
    assert_eq!(body["transport"], serde_json::json!("SimConnect LVAR"));
    assert_eq!(
        body["eventName"],
        serde_json::json!("BBS_EFBX_SET_TOTAL_FUEL_LBS")
    );
    assert_eq!(body["mode"], serde_json::json!("instant"));
    assert_eq!(body["requestedTotalKg"], serde_json::json!(1000.0));

    // The original writes the amount of the fuel of the BlueBird 757 in
    // pounds.
    let variables = aircraft.variables();
    assert_eq!(variables.len(), 1);
    assert_eq!(variables[0].0, "L:BBS_EFBX_SET_TOTAL_FUEL_LBS");
    assert!((variables[0].1 - 1000.0 * 2.204_622_621_85).abs() < 0.001);

    server.shutdown();
}

#[test]
fn sends_the_event_of_the_fuel_to_the_inibuilds_aircraft_with_the_fuel_route() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "inibuilds-aircraft");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1200, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["strategy"], serde_json::json!("iniBuildsSetFuelEvent"));
    assert_eq!(
        body["transport"],
        serde_json::json!("SimConnect client event")
    );
    assert_eq!(body["eventName"], serde_json::json!("INIB.SET_FUEL"));

    let events = aircraft.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].1, "INIB.SET_FUEL");
    assert_eq!(events[0].2, 1200);

    server.shutdown();
}

#[test]
fn writes_the_variables_of_the_fuel_of_the_flybywire_aircraft() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "flybywire-aircraft");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 3000, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(
        body["strategy"],
        serde_json::json!("fbwA32nxDistributedFuelTargetLvars")
    );
    assert_eq!(body["aircraft"], serde_json::json!("FlyByWire A32NX"));
    assert_eq!(body["fbwRefuelRateSetting"], serde_json::json!(2));

    // The original writes the amount of the fuel into the local variables of
    // the electronic flight bag of the aircraft.
    let variables = aircraft.variables();
    let names = variables
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>();
    assert!(names.contains(&"L:A32NX_FUEL_DESIRED"));
    assert!(names.contains(&"L:A32NX_FUEL_TOTAL_DESIRED"));
    assert!(names.contains(&"L:A32NX_FUEL_LEFT_AUX_DESIRED"));
    assert!(names.contains(&"L:A32NX_FUEL_CENTER_DESIRED"));
    assert!(names.contains(&"L:A32NX_REFUEL_STARTED_BY_USR"));
    assert_eq!(variables.len(), 10);

    let desired = variables
        .iter()
        .find(|(name, _)| name == "L:A32NX_FUEL_DESIRED")
        .map(|(_, value)| *value)
        .expect("the desired fuel of the aircraft");
    assert_eq!(desired, 3000.0);

    server.shutdown();
}

#[test]
fn writes_the_fuel_of_the_fslabs_aircraft_through_its_service() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fslabs-aircraft");
    let token = shell_token(&server);

    let service = MockFslabs::start();
    server.set_fslabs_set_fuel_url(Some(format!("http://{}/Sim/SetFuel", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1000, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["strategy"], serde_json::json!("fslabsSetFuelEndpoint"));
    assert_eq!(
        body["endpoint"],
        serde_json::json!("http://localhost:8080/Sim/SetFuel")
    );

    // The original writes the amount of the fuel in kilograms into the
    // service of the aircraft.
    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /Sim/SetFuel?Fuel=1000 "));

    server.shutdown();
}

#[test]
fn writes_the_fuel_of_the_fenix_aircraft_through_its_service() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix-aircraft");
    let token = shell_token(&server);

    let service = MockFenix::start(vec![
        (
            "EfbxCurrentFuel".to_owned(),
            r#"{"data":{"dataRef":{"totalFuelKG":{"value":1000}}}}"#.to_owned(),
        ),
        (
            "EfbxSetRefuelingPower".to_owned(),
            r#"{"data":{"dataRef":{"writeBool":true}}}"#.to_owned(),
        ),
        (
            "EfbxSetTotalFuel".to_owned(),
            r#"{"data":{"dataRef":{"writeFloat":true}}}"#.to_owned(),
        ),
        (
            "EfbxSetFuelTarget".to_owned(),
            r#"{"data":{"dataRef":{"writeFloat":true}}}"#.to_owned(),
        ),
    ]);
    server.set_fenix_graphql_url(Some(format!("http://{}/graphql", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1000, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["strategy"], serde_json::json!("fenixGraphQlFuel"));
    assert_eq!(body["currentFuelSource"], serde_json::json!("fenixGraphQl"));
    assert_eq!(body["currentFuelKg"], serde_json::json!(1000.0));
    assert_eq!(body["targetFuelKg"], serde_json::json!(1000.0));

    // The original switches the refuelling power of the aircraft on, writes
    // the target of the fuel and writes the total fuel of the aircraft.
    let requests = service.requests();
    assert!(requests
        .iter()
        .any(|request| request.contains("aircraft.refuel.refuelingPower")));
    assert!(requests
        .iter()
        .any(|request| request.contains("aircraft.refuel.fuelTarget.kg")));
    assert!(requests
        .iter()
        .any(|request| request.contains("aircraft.fuel.total.amount.kg")));

    server.shutdown();
}

#[test]
fn writes_the_fuel_of_the_pmdg_737_through_its_cdu() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "pmdg-aircraft");
    let token = shell_token(&server);

    // The original drives the right CDU of the PMDG 737 itself. It does not
    // speak to a tool of FS Actions.
    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1200, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(
        body["strategy"],
        serde_json::json!("pmdg737CduFsActionsFuel")
    );
    assert_eq!(body["mode"], serde_json::json!("instant"));
    assert_eq!(body["durationSeconds"], serde_json::json!(0));
    assert_eq!(body["targetFuelKg"], serde_json::json!(1200.0));
    assert_eq!(body["pmdgManualCduFuelUnit"], serde_json::json!("auto"));
    assert!(body["note"]
        .as_str()
        .expect("the note of the order")
        .contains("PMDG 737 right CDU FUEL page"));

    // The original walks the menu of the CDU, the page of the FS Actions and
    // the page of the fuel and writes the amount into the scratchpad.
    let keys: Vec<u32> = aircraft
        .cdu_keys()
        .into_iter()
        .map(|(_, event)| event)
        .collect();
    assert_eq!(
        keys,
        vec![
            70_255, // the menu
            70_248, // the key of the FS Actions
            70_238, // the key of the page of the fuel
            70_265, // the digit 1
            70_266, // the digit 2
            70_275, // the digit 0
            70_275, // the digit 0
            70_238, // the key that takes the amount
        ]
    );

    server.shutdown();
}

#[test]
fn writes_the_fuel_of_the_pmdg_777_through_its_cdu() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "pmdg777-aircraft");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 500, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(
        body["strategy"],
        serde_json::json!("pmdg777CduFsActionsFuel")
    );
    assert_eq!(body["mode"], serde_json::json!("instant"));
    assert_eq!(body["targetFuelKg"], serde_json::json!(500.0));
    assert!(body["note"]
        .as_str()
        .expect("the note of the order")
        .contains("PMDG 777 centre CDU FUEL page"));

    // The original drives the centre CDU of the PMDG 777 and does not read
    // its screen.
    let keys: Vec<u32> = aircraft
        .cdu_keys()
        .into_iter()
        .map(|(_, event)| event)
        .collect();
    assert_eq!(keys[0], 70_307); // the menu
    assert_eq!(keys[1], 70_296); // the key of the page of the fuel
    assert_eq!(keys[2], 70_285); // the key of the page of the fuel
                                 // The original clears the scratchpad ten times before it writes.
    assert_eq!(keys[3..13], [70_352; 10]);
    // The amount of the fuel follows in the unit of the aircraft.
    assert_eq!(keys[13], 70_315); // the digit 5
    assert_eq!(keys[14], 70_321); // the digit 0
    assert_eq!(keys[15], 70_321); // the digit 0
    assert_eq!(keys[16], 70_285); // the key that takes the amount

    server.shutdown();
}

#[test]
fn writes_the_fuel_of_the_pmdg_737_in_pounds_when_the_aircraft_uses_pounds() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "pmdg-aircraft");
    let token = shell_token(&server);

    // The original asks the aircraft for the unit of its weight and writes
    // the amount of the fuel in the unit of the aircraft.
    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1000, "method": "instant", "PmdgManualFuelUnits": "LBS"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["pmdgManualCduFuelUnit"], serde_json::json!("LBS"));

    // The original writes the amount in pounds into the scratchpad.
    let keys: Vec<u32> = aircraft
        .cdu_keys()
        .into_iter()
        .map(|(_, event)| event)
        .collect();
    let digits: Vec<u32> = keys[3..7].to_vec();
    assert_eq!(digits, vec![70_266, 70_266, 70_275, 70_269]);

    server.shutdown();
}

#[test]
fn refuses_the_fuel_of_the_pmdg_737_that_cannot_find_the_unit_of_the_aircraft() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.bind_account("12345").expect("bind the test account");
    server.set_aircraft_profiles(Some(Arc::new(
        openefb_server::AircraftProfileCatalogue::parse(TEST_ADAPTER_AIRCRAFT_PROFILES)
            .expect("the test aircraft profiles of the adapters"),
    )));
    let aircraft = Arc::new(FakeAircraft::new().with_pmdg_weight_unit(None));
    server.set_aircraft_ops(Arc::clone(&aircraft) as Arc<dyn openefb_server::AircraftOps>);

    let mut state = SimState {
        connected: true,
        running: true,
        title: Some("Adapter Aircraft".to_owned()),
        aircraft_folder: Some("pmdg-aircraft".to_owned()),
        ..SimState::default()
    };
    state.location.on_ground = true;
    state.location.engines_running = vec![false, false];
    state.updated_at = Some(SystemTime::now());
    server.publish_sim_state(state);

    let token = shell_token(&server);
    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1000, "method": "instant"}"#,
    );
    assert_eq!(response.status, 500);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("pmdg_cdu_fuel_failed"));
    assert!(body["detail"]
        .as_str()
        .expect("the message of the failure")
        .contains("CDU units could not be detected"));
    // The original does not send a key to an aircraft whose unit it does not
    // know.
    assert!(aircraft.cdu_keys().is_empty());

    server.shutdown();
}

#[test]
fn reports_the_progressive_fuel_of_the_pmdg_737() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "pmdg-aircraft");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1200, "method": "progressive", "durationSeconds": 6}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(
        body["strategy"],
        serde_json::json!("pmdg737CduFsActionsFuelProgressive")
    );
    assert_eq!(body["mode"], serde_json::json!("progressive"));
    assert_eq!(body["durationSeconds"], serde_json::json!(6));

    server.shutdown();
}

#[test]
fn writes_the_fuel_of_the_tfdi_md11_through_its_electronic_flight_bag() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) =
        start_with_adapter_aircraft_and_tanks(&frontend, "tfdi-aircraft", tfdi_md11_tanks());
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 10000, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["strategy"], serde_json::json!("tfdiMd11DirectTanks"));
    assert_eq!(body["mode"], serde_json::json!("instant"));
    assert_eq!(body["durationSeconds"], serde_json::json!(0));
    assert_eq!(body["targetFuelKg"], serde_json::json!(10000.0));
    assert_eq!(body["targetFuelLb"], serde_json::json!(22046.2));

    // The original writes the register of the fuel of the electronic flight
    // bag of the aircraft in pounds and the tanks of the aircraft in US
    // gallons.
    let variables = aircraft.variables();
    let register = variables
        .iter()
        .find(|(name, _)| name == "L:MD11_EFB_PAYLOAD_FUEL")
        .expect("the register of the fuel");
    assert!((register.1 - 10_000.0 * 2.204_622_621_85).abs() < 0.000_001);

    let tank = |name: &str| -> f64 {
        variables
            .iter()
            .find(|(written, _)| written == name)
            .map(|(_, value)| *value)
            .unwrap_or(f64::NAN)
    };
    // The original fills the two main tanks with a third of the amount of the
    // fuel and puts the rest into the centre tank.
    let main = 10_000.0 / 3.028_328 / 3.0;
    assert!((tank("L:MD11_EXTCTL_FUEL_TANK1") - main).abs() < 0.000_001);
    assert!((tank("L:MD11_EXTCTL_FUEL_TANK3") - main).abs() < 0.000_001);
    assert!((tank("L:MD11_EXTCTL_FUEL_TANK2") - main).abs() < 0.000_001);
    assert_eq!(tank("L:MD11_EXTCTL_FUEL_AUXUPR"), 0.0);
    assert_eq!(tank("L:MD11_EXTCTL_FUEL_AUXLWR"), 0.0);
    assert_eq!(tank("L:MD11_EXTCTL_FUEL_TAIL"), 0.0);
    // The extended range of the aircraft is off, so the port does not write
    // the tanks of the extended range.
    assert!(tank("L:MD11_EXTCTL_FUEL_FWDAUXL").is_nan());

    server.shutdown();
}

#[test]
fn writes_the_fuel_of_the_tfdi_md11_through_its_own_route() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) =
        start_with_adapter_aircraft_and_tanks(&frontend, "tfdi-aircraft", tfdi_md11_tanks());
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/tfdi/md11/setfuel",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 5000}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["aircraft"], serde_json::json!("TFDi MD-11"));
    assert_eq!(body["mode"], serde_json::json!("instant"));
    assert_eq!(body["finalFuelKg"], serde_json::json!(5000.0));
    assert_eq!(body["finalFuelLb"], serde_json::json!(11023.1));

    let variables = aircraft.variables();
    assert!(variables
        .iter()
        .any(|(name, _)| name == "L:MD11_EFB_PAYLOAD_FUEL"));
    assert!(variables
        .iter()
        .any(|(name, _)| name == "L:MD11_EXTCTL_FUEL_TANK1"));

    server.shutdown();
}

#[test]
fn refuses_the_fuel_of_the_tfdi_md11_that_does_not_fit_into_its_tanks() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) =
        start_with_adapter_aircraft_and_tanks(&frontend, "tfdi-aircraft", tfdi_md11_tanks());
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/tfdi/md11/setfuel",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 200000}"#,
    );
    assert_eq!(response.status, 500);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert!(body["error"]
        .as_str()
        .expect("the message of the failure")
        .contains("exceeds standard tank capacity"));

    server.shutdown();
}

#[test]
fn writes_the_fuel_of_the_inibuilds_a380_into_the_comm_bus_of_the_simulator() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "ini-a380-aircraft");
    let token = shell_token(&server);

    // The original writes the fuel of the iniBuilds A380 into the CommBus of
    // the simulator and lets the simulator broadcast it to every gauge.
    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1000, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(
        body["strategy"],
        serde_json::json!("iniBuildsA380CommBusRefuelEvent")
    );
    assert_eq!(body["transport"], serde_json::json!("CommBus"));
    assert_eq!(body["eventName"], serde_json::json!("RefuelEvent"));
    assert_eq!(body["mode"], serde_json::json!("instant"));
    assert_eq!(
        body["commBusPayload"],
        serde_json::json!({ "EventName": 0, "FuelAmount": 1000 })
    );

    let events = aircraft.comm_bus_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, "RefuelEvent");
    assert_eq!(
        events[0].1,
        openefb_simconnect::transport::CommBusBroadcast::Default
    );
    assert_eq!(
        String::from_utf8_lossy(&events[0].2),
        r#"{"EventName":0,"FuelAmount":1000}"#
    );

    server.shutdown();
}

#[test]
fn writes_the_fuel_of_the_inibuilds_a220_into_a_fixed_message_of_the_comm_bus() {
    let frontend = TestFrontend::create();
    let (mut server, aircraft) = start_with_adapter_aircraft(&frontend, "ini-a220-aircraft");
    let token = shell_token(&server);

    // The original marshals the message of the fuel of the iniBuilds A220
    // into thirty-two bytes, because the gauge of the aircraft expects a
    // fixed size, and broadcasts it to the WASM gauges.
    let response = http_post(
        server.local_addr,
        "/efbx/fuel/set",
        &[("X-EFBX-Access", &token)],
        br#"{"totalKg": 1000, "method": "instant"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid fuel JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(
        body["strategy"],
        serde_json::json!("iniBuildsA220CommBusFuelEvent")
    );
    assert_eq!(body["transport"], serde_json::json!("CommBus"));
    assert_eq!(body["eventName"], serde_json::json!("FuelEvent"));
    assert_eq!(
        body["commBusPayload"],
        serde_json::json!({ "fuelAmountInKg": 1000 })
    );

    let events = aircraft.comm_bus_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, "FuelEvent");
    assert_eq!(
        events[0].1,
        openefb_simconnect::transport::CommBusBroadcast::Wasm
    );
    assert_eq!(events[0].2.len(), 32);
    let payload = String::from_utf8_lossy(&events[0].2);
    assert!(payload.starts_with(r#"{"fuelAmountInKg":1000}"#));
    assert!(payload[23..].chars().all(|character| character == ' '));

    server.shutdown();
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

/// The plan of SimBrief in the format of JSON that the mock service answers.
const SIMBRIEF_PLAN_JSON: &str = r#"{"params":{"request_id":"plan-42","units":"kgs"},
  "origin":{"icao_code":"EDDF"},"destination":{"icao_code":"EGLL"},
  "weights":{"pax_count_actual":180,"cargo":1200},"fuel":{"plan_ramp":9500}}"#;

/// The plan of SimBrief in the format of XML that the mock service answers.
const SIMBRIEF_PLAN_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?><SimBrief><params><request_id>plan-42</request_id></params></SimBrief>"#;

/// A tiny HTTP/1.1 mock of the public service of SimBrief.
///
/// The service answers the plan of the pilot in the format of JSON and in
/// the format of XML, so the mock inspects the query of the request.
struct MockSimBrief {
    address: SocketAddr,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}

impl MockSimBrief {
    /// Starts a service that answers the two documents of the plan.
    fn start(json_body: &str, xml_body: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock service");
        let address = listener.local_addr().expect("mock service address");
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));

        let json_body = json_body.to_owned();
        let xml_body = xml_body.to_owned();
        let recorded = Arc::clone(&requests);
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
            if let Ok(mut recorded) = recorded.lock() {
                recorded.push(text.clone());
            }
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

        Self { address, requests }
    }

    /// The requests that the service received.
    fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .map(|requests| requests.clone())
            .unwrap_or_default()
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

#[test]
fn refuses_a_headerless_refresh_of_simbrief_before_it_reaches_the_service() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();

    let refresh = http_request(server.local_addr, "GET", "/efbx/simbrief/refresh", &[]);
    assert_eq!(refresh.status, 403);
    assert_eq!(refresh.header("x-efbx-access-error"), Some("missing_token"));
    assert_eq!(
        refresh.body,
        br#"{"success":false,"error":"access_denied"}"#
    );

    server.shutdown();
}

#[test]
fn refreshes_the_plan_of_simbrief_and_serves_it_again() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    write_simbrief_settings(&app_data, "42", "pilot");
    server.set_app_data_root(Some(app_data.clone()));
    let service = MockSimBrief::start(SIMBRIEF_PLAN_JSON, SIMBRIEF_PLAN_XML);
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
    assert_eq!(
        refresh.status,
        200,
        "{}",
        String::from_utf8_lossy(&refresh.body)
    );
    assert_eq!(
        refresh.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    let body: serde_json::Value =
        serde_json::from_slice(&refresh.body).expect("valid refresh JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["simBriefUser"], serde_json::json!("pilot"));
    assert_eq!(body["lookupType"], serde_json::json!("username"));
    assert_eq!(body["requestId"], serde_json::json!("plan-42"));
    assert_eq!(body["static_id"], serde_json::Value::Null);

    // The original asks the service for the plan in both formats.
    let requests = service.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests
        .iter()
        .any(|request| request.contains("username=pilot&json=1")));
    assert!(requests
        .iter()
        .any(|request| request.contains("xml.fetcher.php?username=pilot ")));

    let plan = http_request(
        server.local_addr,
        "GET",
        "/efbx/simbrief",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(plan.status, 200);
    assert_eq!(plan.header("content-type"), Some("application/json"));
    assert_eq!(plan.header("x-efbx-simbrief-user"), Some("pilot"));
    let body: serde_json::Value = serde_json::from_slice(&plan.body).expect("valid plan JSON");
    assert_eq!(body["params"]["request_id"], serde_json::json!("plan-42"));
    assert_eq!(body["origin"]["icao_code"], serde_json::json!("EDDF"));

    let xml = http_request(
        server.local_addr,
        "GET",
        "/efbx/simbrief/xml",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(xml.status, 200);
    assert_eq!(
        xml.header("content-type"),
        Some("application/xml; charset=utf-8")
    );
    assert!(String::from_utf8_lossy(&xml.body).contains("<request_id>plan-42</request_id>"));

    let request_id = http_request(
        server.local_addr,
        "GET",
        "/efbx/simbrief/request-id",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(request_id.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&request_id.body).expect("valid request identifier JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["cached"], serde_json::json!(true));
    assert_eq!(body["requestId"], serde_json::json!("plan-42"));

    server.shutdown();
}

#[test]
fn refuses_a_refresh_of_simbrief_without_a_configured_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    write_simbrief_settings(&app_data, "42", "");
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let refresh = http_post(
        server.local_addr,
        "/efbx/simbrief/refresh",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(refresh.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&refresh.body).expect("valid refresh JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("simbrief_user_not_configured")
    );

    server.shutdown();
}

#[test]
fn refuses_a_refresh_of_simbrief_with_a_broken_body() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    write_simbrief_settings(&app_data, "42", "pilot");
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let broken = http_post(
        server.local_addr,
        "/efbx/simbrief/refresh",
        &[("X-EFBX-Access", &token)],
        b"not json",
    );
    assert_eq!(broken.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&broken.body).expect("valid refresh JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_json"));

    let static_id = http_post(
        server.local_addr,
        "/efbx/simbrief/refresh",
        &[("X-EFBX-Access", &token)],
        br#"{"static_id":"plan 1"}"#,
    );
    assert_eq!(static_id.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&static_id.body).expect("valid refresh JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_static_id"));

    server.shutdown();
}

#[test]
fn reports_the_missing_plan_of_simbrief() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let plan = http_request(
        server.local_addr,
        "GET",
        "/efbx/simbrief",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(plan.status, 404);
    let body: serde_json::Value = serde_json::from_slice(&plan.body).expect("valid plan JSON");
    assert_eq!(body["error"], serde_json::json!("simbrief_plan_not_cached"));

    let xml = http_request(
        server.local_addr,
        "GET",
        "/efbx/simbrief/xml",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(xml.status, 404);
    assert!(String::from_utf8_lossy(&xml.body).contains("simbrief_plan_not_cached"));

    let request_id = http_request(
        server.local_addr,
        "GET",
        "/efbx/simbrief/request-id",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(request_id.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&request_id.body).expect("valid request identifier JSON");
    assert_eq!(body["cached"], serde_json::json!(false));
    assert_eq!(body["requestId"], serde_json::Value::Null);

    server.shutdown();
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

    /// The calls that the route made.
    fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .map(|calls| calls.clone())
            .unwrap_or_default()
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
fn imports_the_plan_of_simbrief_into_the_fenix_aircraft() {
    let frontend = TestFrontend::create();
    let (mut server, importer) = start_with_fenix_aircraft(
        &frontend,
        fenix_import_answers("plan-1", "plan-42", "true,true,true,true"),
    );
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/fenix/simbrief/apply",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid import JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["accepted"], serde_json::json!(true));
    assert_eq!(body["completed"], serde_json::json!(true));
    assert_eq!(body["mode"], serde_json::json!("fenix_v3_native_verified"));
    assert_eq!(body["requestId"], serde_json::json!("plan-42"));
    assert_eq!(body["pax"], serde_json::json!(4));
    assert_eq!(body["cargoKg"], serde_json::json!(1200));
    assert_eq!(body["fuelKg"], serde_json::json!(9500));
    assert_eq!(body["verified"], serde_json::json!(true));

    // The original opens the electronic flight bag of the aircraft and
    // clicks the control of the import.
    let calls = importer.calls();
    assert_eq!(calls.first().map(String::as_str), Some("start:A320"));
    assert!(calls.iter().any(|call| call == "finish"));

    server.shutdown();
}

#[test]
fn imports_the_plan_of_simbrief_without_the_hidden_electronic_flight_bag() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix");
    let app_data = test_app_data();
    write_simbrief_settings(&app_data, "42", "pilot");
    server.set_app_data_root(Some(app_data.clone()));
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

    // The cabin of the aircraft already holds the booking of the plan, so
    // the original applies the planning of the plan without the hidden
    // electronic flight bag of the aircraft.
    let fenix = MockFenix::start(fenix_import_answers(
        "plan-42",
        "plan-42",
        "true,true,true,true",
    ));
    server.set_fenix_graphql_url(Some(format!("http://{}/graphql", fenix.address)));
    server.set_fenix_efb_importer(None);

    let response = http_post(
        server.local_addr,
        "/efbx/fenix/simbrief/import",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid import JSON");
    assert_eq!(body["requestId"], serde_json::json!("plan-42"));
    assert_eq!(body["verified"], serde_json::json!(true));

    server.shutdown();
}

#[test]
fn refuses_the_import_of_the_plan_of_simbrief_with_another_method() {
    let frontend = TestFrontend::create();
    let (mut server, _importer) = start_with_fenix_aircraft(
        &frontend,
        fenix_import_answers("plan-1", "plan-42", "true,true,true,true"),
    );
    let token = shell_token(&server);

    // The original registers the route for `POST` only, so its access
    // policy refuses every other method before the route sees it. The
    // route itself answers `405 post_required` when the policy only
    // audits the request.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/fenix/simbrief/import",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 403);
    assert_eq!(
        response.header("x-efbx-access-error"),
        Some("page_not_allowed")
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid import JSON");
    assert_eq!(body["error"], serde_json::json!("access_denied"));

    server.shutdown();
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
fn refuses_the_import_of_the_plan_of_simbrief_without_a_cached_plan() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/fenix/simbrief/apply",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid import JSON");
    assert_eq!(body["error"], serde_json::json!("no_cached_simbrief_plan"));

    server.shutdown();
}

#[test]
fn refuses_the_import_of_the_plan_of_simbrief_for_another_aircraft() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "inibuilds-aircraft");
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/fenix/simbrief/apply",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid import JSON");
    assert_eq!(body["error"], serde_json::json!("fenix_not_detected"));

    server.shutdown();
}

#[test]
fn refuses_the_import_of_the_plan_of_simbrief_without_an_account() {
    let frontend = TestFrontend::create();
    let (mut server, _aircraft) = start_with_adapter_aircraft(&frontend, "fenix");
    let app_data = test_app_data();
    write_simbrief_settings(&app_data, "42", "pilot");
    server.set_app_data_root(Some(app_data.clone()));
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

    // The pilot removes the account of SimBrief after the plan was
    // downloaded, so the connector cannot name the account in the
    // electronic flight bag of the aircraft.
    let app_data = test_app_data();
    write_simbrief_settings(&app_data, "42", "");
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
        serde_json::json!("simbrief_user_not_configured")
    );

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

#[test]
fn reports_the_failure_of_the_hidden_electronic_flight_bag() {
    let frontend = TestFrontend::create();
    let (mut server, importer) = start_with_fenix_aircraft(
        &frontend,
        fenix_import_answers("plan-1", "plan-42", "true,true,true,true"),
    );
    importer
        .failures
        .lock()
        .expect("the failures of the double")
        .push("start".to_owned());
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/fenix/simbrief/apply",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid import JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("fenix_planning_apply_failed")
    );
    assert_eq!(body["nativeAccepted"], serde_json::json!(false));

    server.shutdown();
}

/// A registration of the start of Windows that only records its calls.
#[derive(Default)]
struct RecordedStartup {
    calls: std::sync::Mutex<Vec<Option<String>>>,
}

impl RecordedStartup {
    fn commands(&self) -> Vec<Option<String>> {
        self.calls.lock().expect("the recorded calls").clone()
    }
}

impl openefb_server::WindowsStartup for RecordedStartup {
    fn register(&self, command: Option<&str>) -> Result<(), String> {
        self.calls
            .lock()
            .expect("the recorded calls")
            .push(command.map(str::to_owned));
        Ok(())
    }
}

/// A dialog that always chooses the same folder.
struct FixedPathPicker {
    answer: Option<PathBuf>,
}

impl openefb_server::PathPicker for FixedPathPicker {
    fn pick_folder<'a>(
        &'a self,
        _current: Option<&'a Path>,
        _title: &'a str,
        _key: &'a str,
    ) -> openefb_server::PathPickerAnswer<'a> {
        let answer = self.answer.clone();
        Box::pin(async move { Ok(answer) })
    }

    fn pick_file<'a>(
        &'a self,
        _title: &'a str,
        _filter: &'a str,
    ) -> openefb_server::PathPickerAnswer<'a> {
        let answer = self.answer.clone();
        Box::pin(async move { Ok(answer) })
    }
}

#[test]
fn serves_the_preference_of_the_start_of_windows() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let startup = Arc::new(RecordedStartup::default());
    server.set_windows_startup(Arc::clone(&startup) as Arc<dyn openefb_server::WindowsStartup>);
    let token = shell_token(&server);

    let read = http_request(
        server.local_addr,
        "GET",
        "/efbx/settings/windows-startup",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(read.status, 200);
    assert_eq!(read.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&read.body).expect("valid startup JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["preference"], serde_json::json!("none"));

    let invalid = http_post(
        server.local_addr,
        "/efbx/settings/windows-startup",
        &[("X-EFBX-Access", &token)],
        br#"{"preference":"sometimes"}"#,
    );
    assert_eq!(invalid.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&invalid.body).expect("valid startup JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("The Windows startup preference must be none, windowed, or host.")
    );
    assert!(startup.commands().is_empty());

    let malformed = http_post(
        server.local_addr,
        "/efbx/settings/windows-startup",
        &[("X-EFBX-Access", &token)],
        b"not json",
    );
    assert_eq!(malformed.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&malformed.body).expect("valid startup JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_json"));

    let changed = http_post(
        server.local_addr,
        "/efbx/settings/windows-startup",
        &[("X-EFBX-Access", &token)],
        br#"{"preference":"windowed"}"#,
    );
    assert_eq!(changed.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&changed.body).expect("valid startup JSON");
    assert_eq!(body["preference"], serde_json::json!("windowed"));

    // The registration of Windows points at the executable of the port and
    // carries the argument of the window.
    let commands = startup.commands();
    assert_eq!(commands.len(), 1);
    let command = commands[0].as_deref().expect("a registered command");
    assert!(command.contains("--efbx-windows-startup-windowed"));
    assert!(command.starts_with('"'));

    // The preference is remembered in the settings file of the installation.
    let settings: serde_json::Value = serde_json::from_slice(
        &fs::read(app_data.join("Settings.json")).expect("read the settings file"),
    )
    .expect("valid settings JSON");
    assert_eq!(
        settings["root"]["windowsStartupPreference"],
        serde_json::json!("windowed")
    );

    let read = http_request(
        server.local_addr,
        "GET",
        "/efbx/settings/windows-startup",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value = serde_json::from_slice(&read.body).expect("valid startup JSON");
    assert_eq!(body["preference"], serde_json::json!("windowed"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn serves_the_settings_of_the_backups() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let read = http_request(
        server.local_addr,
        "GET",
        "/efbx/settings/backups",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(read.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&read.body).expect("valid backup JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["custom"], serde_json::json!(false));
    assert_eq!(body["location"], serde_json::json!(""));
    assert_eq!(
        body["settingsMirrorFolder"],
        serde_json::json!("Not enabled")
    );
    assert_eq!(
        body["logbookMirrorFolder"],
        serde_json::json!("Not enabled")
    );
    assert_eq!(
        body["settingsBackupFolder"],
        serde_json::json!(app_data.to_string_lossy())
    );

    let invalid = http_post(
        server.local_addr,
        "/efbx/settings/backups",
        &[("X-EFBX-Access", &token)],
        br#"{"action":"rename"}"#,
    );
    assert_eq!(invalid.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&invalid.body).expect("valid backup JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_action"));

    // The port has no window of its own, so the dialog of the file system is
    // not available until the shell provides it.
    let unavailable = http_post(
        server.local_addr,
        "/efbx/settings/backups",
        &[("X-EFBX-Access", &token)],
        br#"{"action":"select"}"#,
    );
    assert_eq!(unavailable.status, 503);
    let body: serde_json::Value =
        serde_json::from_slice(&unavailable.body).expect("valid backup JSON");
    assert_eq!(body["error"], serde_json::json!("gui_not_available"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn remembers_the_folder_of_the_backups() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    let backups = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_path_picker(Arc::new(FixedPathPicker {
        answer: Some(backups.clone()),
    }) as Arc<dyn openefb_server::PathPicker>);
    let token = shell_token(&server);

    let selected = http_post(
        server.local_addr,
        "/efbx/settings/backups",
        &[("X-EFBX-Access", &token)],
        br#"{"action":"select"}"#,
    );
    assert_eq!(selected.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&selected.body).expect("valid backup JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["custom"], serde_json::json!(true));
    assert_eq!(
        body["location"],
        serde_json::json!(backups.to_string_lossy())
    );

    // The original creates the folders of the mirrors and remembers the
    // choice in the preferences of the installation.
    assert!(backups.join("Settings").join("History").is_dir());
    let preferences: serde_json::Value = serde_json::from_slice(
        &fs::read(app_data.join("BackupPreferences.json")).expect("read the preferences"),
    )
    .expect("valid preferences JSON");
    assert_eq!(preferences["version"], serde_json::json!(1));
    assert_eq!(
        preferences["root"],
        serde_json::json!(backups.to_string_lossy())
    );
    assert!(preferences["updatedUtc"].is_string());

    let read = http_request(
        server.local_addr,
        "GET",
        "/efbx/settings/backups",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value = serde_json::from_slice(&read.body).expect("valid backup JSON");
    assert_eq!(body["custom"], serde_json::json!(true));
    assert_eq!(
        body["settingsMirrorFolder"],
        serde_json::json!(backups.join("Settings").to_string_lossy())
    );

    let reset = http_post(
        server.local_addr,
        "/efbx/settings/backups",
        &[("X-EFBX-Access", &token)],
        br#"{"action":"reset"}"#,
    );
    assert_eq!(reset.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&reset.body).expect("valid backup JSON");
    assert_eq!(body["custom"], serde_json::json!(false));
    assert_eq!(body["location"], serde_json::json!(""));
    assert!(!app_data.join("BackupPreferences.json").exists());

    let _ = fs::remove_dir_all(&app_data);
    let _ = fs::remove_dir_all(&backups);
    server.shutdown();
}

#[test]
fn serves_the_scratchpad_of_the_frontend() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let read = http_request(
        server.local_addr,
        "GET",
        "/efbx/scratchpad",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(read.status, 200);
    assert_eq!(
        read.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    let body: serde_json::Value =
        serde_json::from_slice(&read.body).expect("valid scratchpad JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["changed"], serde_json::json!(false));
    assert_eq!(body["version"], serde_json::json!(1));
    assert_eq!(body["revision"], serde_json::json!(0));
    assert_eq!(body["pads"], serde_json::json!({}));

    let invalid = http_post(
        server.local_addr,
        "/efbx/scratchpad",
        &[("X-EFBX-Access", &token)],
        br#"{"padId":"other","imageDataUrl":"","width":10,"height":10}"#,
    );
    assert_eq!(invalid.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&invalid.body).expect("valid scratchpad JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_scratchpad_pad"));

    let invalid_image = http_post(
        server.local_addr,
        "/efbx/scratchpad",
        &[("X-EFBX-Access", &token)],
        br#"{"padId":"main","imageDataUrl":"data:text/plain;base64,AA==","width":10,"height":10}"#,
    );
    assert_eq!(invalid_image.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&invalid_image.body).expect("valid scratchpad JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_scratchpad_image"));

    let malformed = http_post(
        server.local_addr,
        "/efbx/scratchpad",
        &[("X-EFBX-Access", &token)],
        b"{",
    );
    assert_eq!(malformed.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&malformed.body).expect("valid scratchpad JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_json"));

    let stored = http_post(
        server.local_addr,
        "/efbx/scratchpad",
        &[("X-EFBX-Access", &token)],
        br#"{"padId":"main","imageDataUrl":"data:image/png;base64,AA==","width":800,"height":600,"knownRevision":0}"#,
    );
    assert_eq!(stored.status, 200);
    assert_eq!(stored.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&stored.body).expect("valid scratchpad JSON");
    assert_eq!(body["padId"], serde_json::json!("main"));
    assert_eq!(body["padRevision"], serde_json::json!(1));

    let read = http_request(
        server.local_addr,
        "GET",
        "/efbx/scratchpad",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value =
        serde_json::from_slice(&read.body).expect("valid scratchpad JSON");
    assert_eq!(body["changed"], serde_json::json!(true));
    assert_eq!(body["revision"], serde_json::json!(1));
    assert_eq!(body["pads"]["main"]["width"], serde_json::json!(800));
    assert_eq!(body["pads"]["main"]["height"], serde_json::json!(600));

    // The frontend that already knows the revision receives no pad.
    let known = http_request(
        server.local_addr,
        "GET",
        "/efbx/scratchpad?since=1",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value =
        serde_json::from_slice(&known.body).expect("valid scratchpad JSON");
    assert_eq!(body["changed"], serde_json::json!(false));
    assert_eq!(body["pads"], serde_json::json!({}));

    // The original keeps the pad of the main panel only.
    let state: serde_json::Value = serde_json::from_slice(
        &fs::read(app_data.join("scratchpad.json")).expect("read the scratchpad"),
    )
    .expect("valid scratchpad JSON");
    assert_eq!(state["Version"], serde_json::json!(1));
    assert_eq!(state["Revision"], serde_json::json!(1));
    assert_eq!(state["Pads"]["main"]["Width"], serde_json::json!(800));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn serves_the_consent_of_the_privacy() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);
    let origin = format!("http://{}", server.local_addr);

    // The original only serves the privacy to a request of the connector.
    let foreign = http_request(
        server.local_addr,
        "GET",
        "/efbx/privacy",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(foreign.status, 403);
    assert_eq!(foreign.header("cache-control"), Some("no-store"));
    assert_eq!(foreign.header("pragma"), Some("no-cache"));
    assert_eq!(foreign.header("access-control-allow-origin"), None);
    let body: serde_json::Value =
        serde_json::from_slice(&foreign.body).expect("valid privacy JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("same_origin_request_required")
    );

    let read = http_request(
        server.local_addr,
        "GET",
        "/efbx/privacy",
        &[("X-EFBX-Access", &token), ("Origin", &origin)],
    );
    assert_eq!(read.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&read.body).expect("valid privacy JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["privacy"]["aggregateUsage"], serde_json::json!(false));
    assert_eq!(
        body["privacy"]["crashDiagnostics"],
        serde_json::json!(false)
    );
    assert_eq!(
        body["required"]["essentialStorage"],
        serde_json::json!(true)
    );
    assert_eq!(
        body["required"]["localConnectorCommunication"],
        serde_json::json!(true)
    );

    // The original only changes the privacy when the request carries the
    // marker of the privacy.
    let unmarked = http_post(
        server.local_addr,
        "/efbx/privacy",
        &[("X-EFBX-Access", &token), ("Origin", &origin)],
        br#"{"aggregateUsage":true}"#,
    );
    assert_eq!(unmarked.status, 403);
    let body: serde_json::Value =
        serde_json::from_slice(&unmarked.body).expect("valid privacy JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("same_origin_request_required")
    );

    let invalid = http_post(
        server.local_addr,
        "/efbx/privacy",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", &origin),
            ("X-EFBX-Privacy", "1"),
        ],
        br#"{"aggregateUsage":"yes"}"#,
    );
    assert_eq!(invalid.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&invalid.body).expect("valid privacy JSON");
    assert_eq!(body["error"], serde_json::json!("boolean_required"));
    assert_eq!(body["field"], serde_json::json!("aggregateUsage"));

    let stored = http_post(
        server.local_addr,
        "/efbx/privacy",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", &origin),
            ("X-EFBX-Privacy", "1"),
        ],
        br#"{"aggregateUsage":true,"crashDiagnostics":false}"#,
    );
    assert_eq!(stored.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&stored.body).expect("valid privacy JSON");
    assert_eq!(body["privacy"]["aggregateUsage"], serde_json::json!(true));

    let consent: serde_json::Value = serde_json::from_slice(
        &fs::read(app_data.join("PrivacyConsent.json")).expect("read the consent"),
    )
    .expect("valid consent JSON");
    assert_eq!(consent["privacyConsentVersion"], serde_json::json!("1.0"));
    assert_eq!(consent["aggregateUsage"], serde_json::json!(true));
    assert_eq!(consent["essentialStorage"], serde_json::json!(true));
    assert_eq!(consent["licenceChecks"], serde_json::json!(true));
    assert_eq!(
        consent
            .get("updateChecks")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        false,
        "update checks are skipped by default"
    );
    assert_eq!(
        consent["localConnectorCommunication"],
        serde_json::json!(true)
    );
    assert!(consent["acceptedAtUtc"].is_string());
    assert!(consent["updatedAtUtc"].is_string());

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn checks_a_path_of_the_machine_of_the_pilot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let missing = http_post(
        server.local_addr,
        "/efbx/admin/path/exists",
        &[("X-EFBX-Access", &token)],
        br#"{"path":"   "}"#,
    );
    assert_eq!(missing.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&missing.body).expect("valid path JSON");
    assert_eq!(body["error"], serde_json::json!("missing_path"));
    assert_eq!(body["exists"], serde_json::json!(false));

    let malformed = http_post(
        server.local_addr,
        "/efbx/admin/path/exists",
        &[("X-EFBX-Access", &token)],
        b"not json",
    );
    assert_eq!(malformed.status, 400);
    let body: serde_json::Value = serde_json::from_slice(&malformed.body).expect("valid path JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_json"));

    // The original expects a folder when the key of the setting does not name
    // an executable.
    let folder = http_post(
        server.local_addr,
        "/efbx/admin/path/exists",
        &[("X-EFBX-Access", &token)],
        br#"{"path":"%TEMP%"}"#,
    );
    assert_eq!(folder.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&folder.body).expect("valid path JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["kind"], serde_json::json!("directory"));
    assert_eq!(body["expectedExtension"], serde_json::json!(""));
    assert!(!body["path"].as_str().unwrap_or_default().contains("%TEMP%"));

    // The original expects an executable when the key of the setting names
    // one, and it compares the extension of the file.
    let executable = http_post(
        server.local_addr,
        "/efbx/admin/path/exists",
        &[("X-EFBX-Access", &token)],
        br#"{"path":"%TEMP%","pathKey":"launch.exePath"}"#,
    );
    assert_eq!(executable.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&executable.body).expect("valid path JSON");
    assert_eq!(body["kind"], serde_json::json!("file"));
    assert_eq!(body["expectedExtension"], serde_json::json!(".exe"));
    assert_eq!(body["exists"], serde_json::json!(false));
    assert_eq!(
        body["message"],
        serde_json::json!("The selected file could not be found.")
    );

    server.shutdown();
}

#[test]
fn asks_the_dialog_of_the_file_system_for_a_folder() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let backups = test_app_data();
    server.set_path_picker(Arc::new(FixedPathPicker {
        answer: Some(backups.clone()),
    }) as Arc<dyn openefb_server::PathPicker>);
    let token = shell_token(&server);

    let chosen = http_post(
        server.local_addr,
        "/efbx/admin/folderpicker",
        &[("X-EFBX-Access", &token)],
        br#"{"requestID":"pick-1","options":{"pathKey":"simPath","simKey":"msfs"}}"#,
    );
    assert_eq!(chosen.status, 200);
    let body: serde_json::Value = serde_json::from_slice(&chosen.body).expect("valid picker JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["requestID"], serde_json::json!("pick-1"));
    assert_eq!(body["cancelled"], serde_json::json!(false));
    assert_eq!(body["path"], serde_json::json!(backups.to_string_lossy()));

    let _ = fs::remove_dir_all(&backups);
    server.shutdown();
}

/// A scripted answer of the mock repository of efbX.
struct MockReply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl MockReply {
    /// An answer with a body of text.
    fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }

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

/// The hash of a package, the way the original computes it.
///
/// The original hashes every file of the folder in the order of their paths
/// and feeds the digest of every file into the digest of the folder.
fn app_package_hash(files: &[(&str, &[u8])]) -> String {
    let mut sorted: Vec<&(&str, &[u8])> = files.iter().collect();
    sorted.sort_by_key(|entry| entry.0.replace('/', "\\"));
    let mut hasher = Sha256::new();
    for (_, bytes) in sorted {
        hasher.update(Sha256::digest(bytes));
    }
    hasher
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            use std::fmt::Write;
            let _ = write!(text, "{byte:02x}");
            text
        })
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
fn downloads_and_installs_the_package_of_an_application() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    server.set_app_stream(Some("public".to_owned()));
    let token = shell_token(&server);

    let files: Vec<(&str, &[u8])> = vec![("app.bin", b"the archive of the application")];
    let service = MockRepository::start(vec![
        MockReply::bytes(
            200,
            &[("X-efbX-App-Hash", &app_package_hash(&files))],
            app_package("eBrief", &files),
        ),
        MockReply::text(200, r#"{"success":true,"userID":"12345"}"#),
    ]);
    server.set_app_repository_origin(Some(format!("http://{}/", service.address)));
    server.set_app_records_origin(Some(format!("http://{}/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/apps/install",
        &[("X-EFBX-Access", &token)],
        br#"{"folderName":"eBrief","repoId":"EBRIEF"}"#,
    );
    assert_eq!(response.status, 202);
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_eq!(response.body, br#"{"started":true}"#);

    // The original publishes the progress of the installation and finishes it.
    let status = wait_for_the_install(&server, &token);
    assert_eq!(status["Succeeded"], serde_json::json!(true));
    assert_eq!(status["Percent"], serde_json::json!(100));
    assert_eq!(status["Stage"], serde_json::json!("Complete"));
    assert_eq!(status["Error"], serde_json::json!(""));

    // The original replaces the folder of the application with the package.
    assert_eq!(
        fs::read(frontend.root.join("eBrief").join("app.bin")).expect("the installed archive"),
        b"the archive of the application"
    );

    // The original asks the repository for the package with the stream and
    // the token of the account.
    let requests = service.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].starts_with("GET /download.php?file=EBRIEF.zip&stream=public"));
    assert!(requests[0].contains("authorization: Bearer stored-access-token"));
    assert!(requests[0].contains("x-efbx-app: efbX"));
    assert!(requests[1].starts_with("POST /apps/addUserApp.php?stream=public"));
    assert!(requests[1].contains("appID=EBRIEF"));

    server.shutdown();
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
fn refuses_a_package_without_a_verification_hash() {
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
        &[],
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

    let status = wait_for_the_install(&server, &token);
    assert_eq!(status["Succeeded"], serde_json::json!(false));
    assert!(status["Error"]
        .as_str()
        .expect("the error of the installation")
        .contains("did not return a verification hash"));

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
fn remembers_the_order_of_the_applications() {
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

    let service = MockRepository::start(vec![
        MockReply::text(200, r#"{"success":true,"userID":"12345"}"#),
        MockReply::text(200, r#"{"success":true,"userID":"12345"}"#),
    ]);
    server.set_app_order_origin(Some(format!("http://{}/php/", service.address)));

    // The original answers the two routes of the order with the same handler.
    for path in ["/efbx/apps/reorder", "/efbx/apps/draft-order"] {
        let response = http_post(
            server.local_addr,
            path,
            &[("X-EFBX-Access", &token)],
            br#"{"appOrder":["WGE2Y4D"]}"#,
        );
        assert_eq!(response.status, 200, "the route {path}");
        assert_eq!(response.header("content-type"), Some("application/json"));
        assert_eq!(response.body, br#"{"reordered":true}"#);
    }

    // The original sends the order that the pilot chose to the backend.
    let requests = service.requests();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert!(request.starts_with("POST /php/updateUserApp.php?stream=public"));
        assert!(request.contains("appOrder=%5B%22WGE2Y4D%22%2C%22EBRIEF%22%5D"));
        assert!(request.contains("authorization: Bearer stored-access-token"));
    }

    // The original removes the draft of the order when the backend has it.
    assert!(!app_data.join("app-order-public.pending.json").exists());

    let _ = fs::remove_dir_all(&app_data);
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
fn refuses_the_order_of_the_applications_without_the_fields() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original refuses a request that does not name the order.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/reorder",
        &[("X-EFBX-Access", &token)],
        br#"{"other":[]}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.header("content-type"), Some("text/plain"));
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing or invalid appOrder"
    );

    // The original needs a token of the account before it changes the order.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/reorder",
        &[("X-EFBX-Access", &token)],
        br#"{"appOrder":["EBRIEF"]}"#,
    );
    assert_eq!(response.status, 401);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "No authenticated efbX access token is available"
    );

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

#[test]
fn commits_the_applications_of_the_onboarding() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_app_stream(Some("public".to_owned()));
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    let token = shell_token(&server);

    // The original has nothing to remember when the journal is empty.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/onboarding/commit",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.body, br#"{"committed":false}"#);

    // The original keeps the applications of the onboarding in a journal.
    fs::write(
        app_data.join("onboarding-apps-public.pending.json"),
        br#"[{"Id":"EBRIEF","Folder":"js"}]"#,
    )
    .expect("write the journal of the onboarding");

    let service = MockRepository::start(vec![MockReply::text(
        200,
        r#"{"success":true,"userID":"12345","appIDs":["EBRIEF"]}"#,
    )]);
    server.set_app_records_origin(Some(format!("http://{}/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/apps/onboarding/commit",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.body, br#"{"committed":true}"#);

    // The original removes the journal when the backend has the applications.
    assert!(!app_data
        .join("onboarding-apps-public.pending.json")
        .exists());

    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /apps/addUserApp.php?stream=public"));
    assert!(requests[0].contains("appIDs=%5B%22EBRIEF%22%5D"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn keeps_the_applications_of_the_onboarding_when_the_backend_refuses() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_app_stream(Some("public".to_owned()));
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    let token = shell_token(&server);

    fs::write(
        app_data.join("onboarding-apps-public.pending.json"),
        br#"[{"Id":"EBRIEF","Folder":"js"}]"#,
    )
    .expect("write the journal of the onboarding");

    let service = MockRepository::start(vec![MockReply::text(200, r#"{"success":false}"#)]);
    server.set_app_records_origin(Some(format!("http://{}/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/apps/onboarding/commit",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 503);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("onboarding_apps_save_pending")
    );

    // The original keeps the journal until the backend has the applications.
    assert!(app_data
        .join("onboarding-apps-public.pending.json")
        .exists());

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn retires_the_route_manual_lite() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.set_app_stream(Some("public".to_owned()));
    let token = shell_token(&server);

    // The original needs a token of the account, because it tells the backend
    // of efbX that the account does not use the retired route manual.
    let response = http_post(
        server.local_addr,
        "/efbx/apps/retire-routemanual-lite",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("login_required"));

    server.shutdown();
}

#[test]
fn removes_the_retired_route_manual_lite() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.set_app_stream(Some("public".to_owned()));
    server
        .apply_session(&test_session(), &[])
        .expect("apply the test session");
    let token = shell_token(&server);

    fs::create_dir_all(frontend.root.join("routemanuallite"))
        .expect("create the retired application");
    fs::write(
        frontend.root.join("routemanuallite").join("index.html"),
        "old",
    )
    .expect("write it");

    let service = MockRepository::start(vec![MockReply::text(
        200,
        r#"{"success":true,"userID":"12345"}"#,
    )]);
    server.set_app_records_origin(Some(format!("http://{}/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/apps/retire-routemanual-lite",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["removed"], serde_json::json!(true));
    assert_eq!(body["migrated"], serde_json::json!(false));
    assert_eq!(body["dataBackup"], serde_json::json!(""));

    // The original removes the retired application of the installation.
    assert!(!frontend.root.join("routemanuallite").exists());

    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /apps/removeUserApp.php?stream=public"));
    assert!(requests[0].contains("appID=RMLITE"));

    server.shutdown();
}

#[test]
fn publishes_the_stream_of_the_applications() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The port cannot name the stream of the repository until the origin of
    // efbX is replaced.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/apps/stream",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 503);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("app_stream_unavailable"));

    server.set_app_stream(Some("beta".to_owned()));
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/apps/stream",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["stream"], serde_json::json!("beta"));

    server.shutdown();
}

#[test]
fn reads_the_stream_of_the_installation_of_the_origin() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockRepository::start(vec![MockReply::text(
        200,
        r#"{"success":true,"stream":"beta"}"#,
    )]);
    server.set_app_records_origin(Some(format!("http://{}/", service.address)));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/installstream?userID=12345",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(response.header("pragma"), Some("no-cache"));
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        r#"{"success":true,"stream":"beta"}"#
    );

    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /stream/update.php?userID=12345&macEnt="));

    server.shutdown();
}

#[test]
fn names_the_failure_of_the_stream_of_the_installation() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The port cannot read the stream of the installation, because the test
    // disables the service of efbX.
    server.set_app_records_origin(None);
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/installstream?userID=12345",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 500);
    assert_eq!(
        response.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    let body: serde_json::Value = serde_json::from_slice(&response.body).expect("valid error JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("install_stream_get_failed")
    );

    server.shutdown();
}

#[test]
fn writes_the_stream_of_the_installation_of_the_origin() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockRepository::start(vec![MockReply::text(200, r#"{"success":true}"#)]);
    server.set_app_records_origin(Some(format!("http://{}/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/admin/installstream",
        &[("X-EFBX-Access", &token)],
        br#"{"userID":"12345","stream":"beta"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["updated"], serde_json::json!(true));
    assert_eq!(body["stream"], serde_json::json!("beta"));

    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /stream/update.php"));
    assert!(requests[0].contains("userID=12345"));
    assert!(requests[0].contains("stream=beta"));

    server.shutdown();
}

#[test]
fn refuses_the_install_stream_without_the_origin() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The port cannot write the stream of the installation, because the test
    // disables the backend of efbX.
    server.set_app_records_origin(None);
    let response = http_post(
        server.local_addr,
        "/efbx/admin/installstream",
        &[("X-EFBX-Access", &token)],
        br#"{"userID":"12345","stream":"beta"}"#,
    );
    assert_eq!(response.status, 500);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Install stream update failed: The service of efbX for the stream of the installation is not configured."
    );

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

/// An answer of the mock of the services of efbX and of its partners.
struct MockAnswer {
    /// The method of the request that the answer serves.
    method: String,
    /// The path of the request that the answer serves, without the query.
    path: String,
    /// The status of the answer.
    status: u16,
    /// The type of the content of the answer.
    content_type: String,
    /// The bytes of the answer.
    body: Vec<u8>,
}

impl MockAnswer {
    /// An answer that holds a document of JSON.
    fn json(method: &str, path: &str, status: u16, body: &str) -> Self {
        Self {
            method: method.to_owned(),
            path: path.to_owned(),
            status,
            content_type: "application/json".to_owned(),
            body: body.as_bytes().to_vec(),
        }
    }

    /// An answer that holds bytes of any kind.
    fn bytes(method: &str, path: &str, status: u16, content_type: &str, body: &[u8]) -> Self {
        Self {
            method: method.to_owned(),
            path: path.to_owned(),
            status,
            content_type: content_type.to_owned(),
            body: body.to_vec(),
        }
    }
}

/// A mock of the services of efbX and of its partners.
///
/// The mock answers every request with the first answer whose method and
/// path match the request, and it records the requests, so that the test may
/// assert on them. The text `__ADDRESS__` of the body of an answer names the
/// address of the mock.
struct MockOrigin {
    address: SocketAddr,
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}

impl MockOrigin {
    fn start(answers: Vec<MockAnswer>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the mock service");
        let address = listener.local_addr().expect("mock service address");
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));

        let recorded = Arc::clone(&requests);
        std::thread::spawn(move || loop {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let request = read_request(&mut stream);
            if let Ok(mut recorded) = recorded.lock() {
                recorded.push(request.clone());
            }
            let mut parts = request.split_whitespace();
            let method = parts.next().unwrap_or_default().to_owned();
            let target = parts.next().unwrap_or_default().to_owned();
            let path = target.split('?').next().unwrap_or_default().to_owned();
            let answer = answers
                .iter()
                .find(|answer| answer.method == method && answer.path == path)
                .or_else(|| answers.iter().find(|answer| answer.path == "*"));
            let (status, content_type, body) = match answer {
                Some(answer) => (
                    answer.status,
                    answer.content_type.clone(),
                    answer.body.clone(),
                ),
                None => (404, "text/plain".to_owned(), b"not found".to_vec()),
            };
            let body = String::from_utf8_lossy(&body).replace("__ADDRESS__", &address.to_string());
            let response = format!(
                "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reason_phrase(status),
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(body.as_bytes());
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
fn refuses_the_charts_without_a_signed_in_user() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/charts?endpoint=listCharts",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["status"], serde_json::json!("unauthorized"));
    assert_eq!(
        body["error"],
        serde_json::json!("Signed-in user unavailable")
    );

    server.shutdown();
}

#[test]
fn refuses_an_unknown_endpoint_of_the_charts() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&test_session(), &[])
        .expect("apply the session of the account");

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/charts?endpoint=listNothing",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["status"], serde_json::json!("invalid"));
    assert_eq!(body["error"], serde_json::json!("Invalid endpoint"));

    server.shutdown();
}

#[test]
fn carries_the_charts_of_the_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&test_session(), &[])
        .expect("apply the session of the account");

    let service = MockOrigin::start(vec![MockAnswer::json(
        "GET",
        "/getCharts.php",
        200,
        r#"{"charts":[{"icao":"EGLL"}]}"#,
    )]);
    server.set_charts_origin(Some(format!("http://{}/", service.address)));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/charts?endpoint=listCharts&icao=EGLL",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200, "body: {:?}", response.body);
    assert_eq!(response.body, br#"{"charts":[{"icao":"EGLL"}]}"#);
    let requests = service.requests();
    assert_eq!(requests.len(), 1, "requests: {requests:?}");
    assert!(requests[0].starts_with("GET /getCharts.php?endpoint=listCharts&icao=EGLL"));
    // The original carries the token of the account and the address of the
    // connector.
    assert!(requests[0]
        .to_ascii_lowercase()
        .contains("authorization: bearer stored-access-token"));
    assert!(requests[0]
        .to_ascii_lowercase()
        .contains("origin: http://localhost:35810"));

    server.shutdown();
}

#[test]
fn keeps_the_files_of_the_charts_in_a_cache() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&test_session(), &[])
        .expect("apply the session of the account");

    let service = MockOrigin::start(vec![MockAnswer::bytes(
        "GET",
        "/getCharts.php",
        200,
        "application/pdf",
        b"%PDF-1.4 chart",
    )]);
    server.set_charts_origin(Some(format!("http://{}/", service.address)));

    let path = "/efbx/charts?endpoint=chartFile&id=EGLL";
    let first = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
    assert_eq!(first.status, 200);
    assert_eq!(first.header("x-efbx-chart-file-cache"), Some("Miss"));
    assert_eq!(first.body, b"%PDF-1.4 chart");

    let second = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
    assert_eq!(second.status, 200);
    assert_eq!(second.header("x-efbx-chart-file-cache"), Some("Hit"));
    assert_eq!(second.body, b"%PDF-1.4 chart");
    // The original asks the service only once for a file that it keeps.
    assert_eq!(service.requests().len(), 1);

    server.shutdown();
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
fn refuses_the_archives_of_the_navigation_data_that_the_original_removed() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/tiles/airspaces/airways.pmtiles",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 410);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Trial navigation archive has been removed.")
    );

    server.shutdown();
}

#[test]
fn carries_the_archives_of_the_tiles() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::bytes(
        "GET",
        "/pmtiles3/airport.pmtiles",
        200,
        "application/octet-stream",
        b"pmtiles-archive",
    )]);
    server.set_tiles_origin(Some(format!("http://{}/", service.address)));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/tiles/pmtiles3/airport.pmtiles",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"pmtiles-archive");

    server.shutdown();
}

#[test]
fn refuses_a_tile_of_the_significant_weather_that_lies_outside_of_the_square() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    for path in [
        "/efbx/sigwx/250725/3/8_5.png",
        "/efbx/sigwx/250725/13/4_5.png",
        "/efbx/sigwx/25072/3/4_5.png",
    ] {
        let response = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
        assert_eq!(response.status, 400, "the path {path}");
    }

    server.shutdown();
}

#[test]
fn carries_the_tiles_of_the_significant_weather() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::bytes(
        "GET",
        "/250725/3/4_5.png",
        200,
        "image/png",
        b"sigwx-tile",
    )]);
    server.set_sigwx_origin(Some(format!("http://{}/", service.address)));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/sigwx/250725/3/4_5.png",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"sigwx-tile");
    assert_eq!(
        response.header("cache-control"),
        Some("public, max-age=21600, immutable")
    );
    let requests = service.requests();
    assert!(requests[0]
        .to_ascii_lowercase()
        .contains("user-agent: efbx sigwx tile proxy"));

    server.shutdown();
}

#[test]
fn refuses_the_stations_of_the_weather_that_the_original_refuses() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    for body in ["dataICAO=", "dataICAO=EGLLX", "dataICAO=EG"] {
        let response = http_post(
            server.local_addr,
            "/efbx/weather/metar",
            &[("X-EFBX-Access", &token)],
            body.as_bytes(),
        );
        assert_eq!(response.status, 400, "the body {body}");
        let answer: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        assert_eq!(
            answer["error"],
            serde_json::json!("invalid_weather_stations")
        );
    }

    server.shutdown();
}

#[test]
fn relays_the_weather_of_the_airports() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::json(
        "GET",
        "/aviation",
        200,
        r#"{"EGLL":{"wind":"240/10"}}"#,
    )]);
    server.set_weather_origin(Some(format!("http://{}/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/weather/metar",
        &[("X-EFBX-Access", &token)],
        b"dataICAO=egll%2CKBOS%2Cegll",
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.body, br#"{"EGLL":{"wind":"240/10"}}"#);
    let requests = service.requests();
    assert!(requests[0].starts_with("GET /aviation?ids=EGLL%2CKBOS"));
    assert!(requests[0]
        .to_ascii_lowercase()
        .contains("user-agent: efbx connector weather relay"));

    server.shutdown();
}

#[test]
fn reports_the_weather_of_the_service_that_cannot_be_reached() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The test disables the service of the weather, so the route reports that
    // the service cannot be reached.
    server.set_weather_origin(None);
    let response = http_post(
        server.local_addr,
        "/efbx/weather/metar",
        &[("X-EFBX-Access", &token)],
        b"dataICAO=EGLL",
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("weather_upstream_error"));

    server.shutdown();
}

#[test]
fn carries_the_tiles_of_the_rain() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&test_session(), &[])
        .expect("apply the session of the account");

    let service = MockOrigin::start(vec![MockAnswer::bytes(
        "GET",
        "/tile.php",
        200,
        "image/png",
        b"rain-tile",
    )]);
    server.set_weather_tiles_origin(Some(format!("http://{}/", service.address)));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/weather/precipitation/2/1/3.png",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"rain-tile");
    assert!(service.requests()[0].starts_with("GET /tile.php?z=2&x=1&y=3"));

    server.shutdown();
}

#[test]
fn refuses_the_tiles_of_the_rain_without_a_signed_in_user() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/weather/precipitation/2/1/3.png",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 401);

    server.shutdown();
}

#[test]
fn refuses_the_share_of_a_screenshot_without_the_premium_apps() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);
    server
        .apply_session(&test_session(), &[])
        .expect("apply the session of the account");

    let response = http_post(
        server.local_addr,
        "/efbx/screenshots/share",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"shot1"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("Premium Apps is required for screenshot sharing.")
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn shares_a_screenshot_with_the_friends_of_the_pilot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");
    server.set_account_status(openefb_server::AccountStatus {
        user_group: 2,
        is_premium: true,
        is_founder: false,
    });

    // The original reads the account and the mode of the place of the picture
    // from the settings of the account.
    fs::write(
        app_data.join("Settings.json"),
        r#"{"root":{"loggedInUserID":"12345"},"12345":{"screenshots":{"friendShareLocation":"hidden"}}}"#,
    )
    .expect("write the settings of the account");

    let screenshots = app_data.join("Screenshots");
    fs::create_dir_all(&screenshots).expect("create the folder of the screenshots");
    let mut picture = image::RgbImage::new(64, 48);
    picture.put_pixel(0, 0, image::Rgb([12, 34, 56]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(picture)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
        .expect("write the screenshot");
    fs::write(screenshots.join("shot1.jpg"), bytes).expect("write the screenshot");

    let service = MockOrigin::start(vec![
        MockAnswer::json(
            "POST",
            "/social/prepareScreenshotShare.php",
            200,
            r#"{"success":true,"shareToken":"share-token","imageUploadUrl":"http://__ADDRESS__/upload/image","thumbnailUploadUrl":"http://__ADDRESS__/upload/thumbnail"}"#,
        ),
        MockAnswer::bytes("PUT", "/upload/image", 200, "text/plain", b"stored"),
        MockAnswer::bytes("PUT", "/upload/thumbnail", 200, "text/plain", b"stored"),
        MockAnswer::json(
            "POST",
            "/social/completeScreenshotShare.php",
            200,
            r#"{"success":true}"#,
        ),
    ]);
    server.set_social_origin(Some(format!("http://{}/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/screenshots/share",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"shot1"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["id"], serde_json::json!("shot1"));
    assert!(body["error"].is_null());

    let requests = service.requests();
    assert_eq!(requests.len(), 4);
    assert!(requests[0].starts_with("POST /social/prepareScreenshotShare.php"));
    assert!(requests[0].contains("\"clientScreenshotId\":\"shot1\""));
    assert!(requests[1].starts_with("PUT /upload/image"));
    assert!(requests[2].starts_with("PUT /upload/thumbnail"));
    assert!(requests[3].starts_with("POST /social/completeScreenshotShare.php"));
    assert!(requests[3].contains("\"shareToken\":\"share-token\""));
    assert!(requests[3].contains("\"locationMode\":\"hidden\""));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn reports_the_share_of_a_screenshot_that_the_service_refuses() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    fs::write(
        app_data.join("Settings.json"),
        r#"{"root":{"loggedInUserID":"12345"},"12345":{}}"#,
    )
    .expect("write the settings of the account");

    let screenshots = app_data.join("Screenshots");
    fs::create_dir_all(&screenshots).expect("create the folder of the screenshots");
    let picture = image::RgbImage::new(64, 48);
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(picture)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
        .expect("write the screenshot");
    fs::write(screenshots.join("shot1.jpg"), bytes).expect("write the screenshot");

    let service = MockOrigin::start(vec![MockAnswer::json(
        "POST",
        "/social/prepareScreenshotShare.php",
        200,
        r#"{"success":false,"error":"The picture is too large."}"#,
    )]);
    server.set_social_origin(Some(format!("http://{}/", service.address)));

    let response = http_post(
        server.local_addr,
        "/efbx/screenshots/share",
        &[("X-EFBX-Access", &token)],
        br#"{"id":"shot1"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("The picture is too large.")
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn relays_the_presence_of_the_social_network() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    let service = MockOrigin::start(vec![MockAnswer::json(
        "GET",
        "/social/presence.php",
        200,
        r#"{"success":true,"pilots":[{"userId":42,"callsign":"EFB123"}]}"#,
    )]);
    server.set_social_origin(Some(format!("http://{}/", service.address)));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/social/presence",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["pilots"][0]["callsign"], serde_json::json!("EFB123"));

    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /social/presence.php"));
    let recorded = requests[0].to_ascii_lowercase();
    assert!(
        recorded.contains("authorization: bearer stored-access-token"),
        "the original sends the access code of the account: {}",
        requests[0]
    );
    assert!(
        recorded.contains("accept: application/json"),
        "the original asks for JSON: {}",
        requests[0]
    );

    server.shutdown();
}

#[test]
fn relays_the_route_of_a_pilot_of_the_social_network() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    let service = MockOrigin::start(vec![MockAnswer::json(
        "GET",
        "/social/presenceTrack.php",
        200,
        r#"{"success":true,"userId":42}"#,
    )]);
    server.set_social_origin(Some(format!("http://{}/", service.address)));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/social/presence-track?userId=42",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["userId"], serde_json::json!(42));

    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /social/presenceTrack.php?userId=42"));

    server.shutdown();
}

#[test]
fn relays_the_routes_of_the_social_network() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    let service = MockOrigin::start(vec![
        MockAnswer::json("GET", "/social/friends.php", 200, r#"{"success":true}"#),
        MockAnswer::json("GET", "/social/requests.php", 200, r#"{"success":true}"#),
        MockAnswer::json("GET", "/social/blocked.php", 200, r#"{"success":true}"#),
        MockAnswer::json("GET", "/social/privacy.php", 200, r#"{"success":true}"#),
        MockAnswer::json("GET", "/social/summary.php", 200, r#"{"success":true}"#),
        MockAnswer::json(
            "GET",
            "/social/realtimeToken.php",
            200,
            r#"{"success":true,"token":"rt-1"}"#,
        ),
        MockAnswer::json("GET", "/social/search.php", 200, r#"{"success":true}"#),
        MockAnswer::json(
            "GET",
            "/social/sharedScreenshots.php",
            200,
            r#"{"success":true}"#,
        ),
        MockAnswer::json(
            "GET",
            "/social/sharedScreenshotUrl.php",
            200,
            r#"{"success":true,"url":"https://example.invalid/x"}"#,
        ),
    ]);
    server.set_social_origin(Some(format!("http://{}/", service.address)));

    let routes = [
        ("/efbx/social/friends", "/social/friends.php"),
        ("/efbx/social/requests", "/social/requests.php"),
        ("/efbx/social/blocked", "/social/blocked.php"),
        ("/efbx/social/privacy", "/social/privacy.php"),
        ("/efbx/social/summary", "/social/summary.php"),
        ("/efbx/social/realtime-token", "/social/realtimeToken.php"),
        ("/efbx/social/search?q=dlh", "/social/search.php?q=dlh"),
        (
            "/efbx/social/shared-screenshots",
            "/social/sharedScreenshots.php",
        ),
        (
            "/efbx/social/shared-screenshots?includeOwn=1",
            "/social/sharedScreenshots.php?includeOwn=1",
        ),
        (
            "/efbx/social/own-screenshot-shares",
            "/social/sharedScreenshots.php?ownOnly=1",
        ),
        (
            "/efbx/social/shared-screenshot-url?id=7",
            "/social/sharedScreenshotUrl.php?id=7",
        ),
    ];
    for (route, _) in routes {
        let response = http_request(
            server.local_addr,
            "GET",
            route,
            &[("X-EFBX-Access", &token)],
        );
        assert_eq!(response.status, 200, "the route {route} is relayed");
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        assert_eq!(
            body["success"],
            serde_json::json!(true),
            "the route {route}"
        );
    }

    let requests = service.requests();
    assert_eq!(requests.len(), routes.len());
    for (route, expected) in routes {
        assert!(
            requests
                .iter()
                .any(|request| request.starts_with(&format!("GET {expected}"))),
            "the route {route} reaches {expected}: {requests:?}"
        );
    }

    server.shutdown();
}

#[test]
fn refuses_a_search_that_is_too_short() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    let service = MockOrigin::start(vec![MockAnswer::json(
        "GET",
        "/social/search.php",
        200,
        r#"{"success":true}"#,
    )]);
    server.set_social_origin(Some(format!("http://{}/", service.address)));

    for query in [
        "",
        "?q=",
        "?q=d",
        "?q=abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz1",
    ] {
        let response = http_request(
            server.local_addr,
            "GET",
            &format!("/efbx/social/search{query}"),
            &[("X-EFBX-Access", &token)],
        );
        assert_eq!(response.status, 400, "the query {query} is refused");
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        assert_eq!(body["success"], serde_json::json!(false));
        assert_eq!(body["error"], serde_json::json!("invalid_search"));
    }

    server.shutdown();
}

#[test]
fn relays_the_changes_of_the_social_network() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    let service = MockOrigin::start(vec![
        MockAnswer::json(
            "POST",
            "/social/sendRequest.php",
            200,
            r#"{"success":true}"#,
        ),
        MockAnswer::json(
            "POST",
            "/social/respondRequest.php",
            200,
            r#"{"success":true}"#,
        ),
        MockAnswer::json(
            "POST",
            "/social/removeFriend.php",
            200,
            r#"{"success":true}"#,
        ),
        MockAnswer::json("POST", "/social/blockUser.php", 200, r#"{"success":true}"#),
        MockAnswer::json(
            "POST",
            "/social/unblockUser.php",
            200,
            r#"{"success":true}"#,
        ),
        MockAnswer::json("POST", "/social/privacy.php", 200, r#"{"success":true}"#),
        MockAnswer::json(
            "POST",
            "/social/revokeScreenshotShare.php",
            200,
            r#"{"success":true}"#,
        ),
    ]);
    server.set_social_origin(Some(format!("http://{}/", service.address)));

    let routes = [
        ("/efbx/social/request", "/social/sendRequest.php"),
        ("/efbx/social/respond", "/social/respondRequest.php"),
        ("/efbx/social/remove", "/social/removeFriend.php"),
        ("/efbx/social/block", "/social/blockUser.php"),
        ("/efbx/social/unblock", "/social/unblockUser.php"),
        ("/efbx/social/privacy", "/social/privacy.php"),
        (
            "/efbx/social/revoke-screenshot",
            "/social/revokeScreenshotShare.php",
        ),
    ];
    for (route, _) in routes {
        let response = http_post(
            server.local_addr,
            route,
            &[("X-EFBX-Access", &token)],
            br#"{"userId":99,"actingUserId":100,"value":"x"}"#,
        );
        assert_eq!(response.status, 200, "the route {route} is relayed");
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        assert_eq!(
            body["success"],
            serde_json::json!(true),
            "the route {route}"
        );
    }

    let requests = service.requests();
    assert_eq!(requests.len(), routes.len());
    for (route, expected) in routes {
        let request = requests
            .iter()
            .find(|request| request.starts_with(&format!("POST {expected}")))
            .unwrap_or_else(|| panic!("the route {route} reaches {expected}: {requests:?}"));
        // The original removes the fields that name the pilot that acts, so
        // that the backend of efbX trusts the access code of the account.
        assert!(
            !request.contains("\"userId\"") && !request.contains("\"actingUserId\""),
            "the route {route} does not name the pilot that acts: {request}"
        );
    }

    server.shutdown();
}

#[test]
fn refuses_a_shared_screenshot_that_has_no_identifier() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    for query in ["", "?id=0", "?id=-2", "?id=abc"] {
        let response = http_request(
            server.local_addr,
            "GET",
            &format!("/efbx/social/shared-screenshot-url{query}"),
            &[("X-EFBX-Access", &token)],
        );
        assert_eq!(response.status, 400, "the query {query} is refused");
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        assert_eq!(body["success"], serde_json::json!(false));
        assert_eq!(
            body["error"],
            serde_json::json!("invalid_shared_screenshot")
        );
    }

    server.shutdown();
}

#[test]
fn refuses_the_route_of_a_pilot_that_has_no_identifier() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    for query in ["", "?userId=0", "?userId=-3", "?userId=abc", "?userId="] {
        let response = http_request(
            server.local_addr,
            "GET",
            &format!("/efbx/social/presence-track{query}"),
            &[("X-EFBX-Access", &token)],
        );
        assert_eq!(response.status, 400, "the query {query} is refused");
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        assert_eq!(body["success"], serde_json::json!(false));
        assert_eq!(body["error"], serde_json::json!("invalid_user"));
    }

    server.shutdown();
}

#[test]
fn refuses_the_presence_of_the_social_network_without_an_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/social/presence",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("not_signed_in"));

    server.shutdown();
}

#[test]
fn reports_the_social_service_that_does_not_answer() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    // The port of the service is closed, so the answer of the connector says
    // that the service of efbX did not answer.
    let address = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the port");
        listener.local_addr().expect("the address of the port")
    };
    server.set_social_origin(Some(format!("http://{address}/")));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/social/presence",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("social_api_unavailable"));

    server.shutdown();
}

#[test]
fn publishes_the_local_addresses_of_the_machine() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    for path in ["/efbx/admin/ipv4", "/efbx/admin/localips"] {
        let response = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
        assert_eq!(response.status, 200, "the route {path} answers");
        assert_eq!(response.header("content-type"), Some("application/json"));
        assert_eq!(
            response.header("cache-control"),
            Some("no-store, no-cache, must-revalidate, max-age=0")
        );
        assert_eq!(response.header("pragma"), Some("no-cache"));

        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        assert!(body["success"].is_boolean(), "the answer names the success");
        assert!(body["hostName"].is_string(), "the answer names the machine");
        assert_eq!(
            body["remoteConnAddr"], body["remoteConnAddr_BU"],
            "the original publishes the same address twice"
        );
        assert!(body["count"].is_u64(), "the answer counts the addresses");
        assert!(
            body["addresses"].is_array(),
            "the answer lists the addresses"
        );
        assert!(
            body["interfaces"].is_array(),
            "the answer lists the interfaces"
        );
        for interface in body["interfaces"]
            .as_array()
            .expect("the list of the interfaces")
        {
            assert!(interface["interfaceName"].is_string());
            assert!(interface["description"].is_string());
            assert!(interface["type"].is_string());
            assert!(interface["ipv4"].is_string());
            assert!(interface["subnetMask"].is_string());
            assert!(interface["isPrivate"].is_boolean());
            assert!(interface["isLinkLocal"].is_boolean());
            assert!(interface["hasDefaultGateway"].is_boolean());
            assert!(interface["selected"].is_boolean());
        }
    }

    server.shutdown();
}

#[test]
fn publishes_the_session_of_the_connector() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/sessionid",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    let session_id = body["sessionID"]
        .as_str()
        .expect("the identifier of the session")
        .to_owned();
    assert!(session_id.contains('-'), "the identifier names the moment");
    assert_eq!(
        session_id.split('-').nth(1).map(str::len),
        Some(12),
        "the identifier ends with twelve hexadecimal characters"
    );

    // The original keeps the same identifier for the whole run of the
    // connector.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/sessionid",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["sessionID"], serde_json::json!(session_id));

    server.shutdown();
}

#[test]
fn closes_the_window_of_efbx_through_the_api() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/admin/killgui",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["guiKilled"], serde_json::json!(true));

    assert_eq!(
        server.take_gui_command(),
        Some(openefb_server::GuiCommand::KillGui),
        "the window of efbX closes"
    );
    assert_eq!(server.take_gui_command(), None, "the command is taken once");

    server.shutdown();
}

#[test]
fn restarts_efbx_after_a_logout() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/user/logout",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["message"],
        serde_json::json!("Logging out and restarting.")
    );

    assert_eq!(
        server.take_gui_command(),
        Some(openefb_server::GuiCommand::Restart),
        "efbX starts again"
    );

    server.shutdown();
}

#[test]
fn restarts_efbx_after_a_retry_of_the_authentication() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/auth/retry",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["restarting"], serde_json::json!(true));

    assert_eq!(
        server.take_gui_command(),
        Some(openefb_server::GuiCommand::Restart),
        "efbX starts again"
    );

    server.shutdown();
}

#[test]
fn creates_the_user_of_the_settings() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/settings/createuser",
        &[("X-EFBX-Access", &token)],
        b"54321",
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("text/plain"));
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "CreateUser data received and stored successfully."
    );

    let settings: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(app_data.join("Settings.json")).expect("read"))
            .expect("valid settings JSON");
    assert_eq!(
        settings["54321"]["index"]["userID"],
        serde_json::json!("54321")
    );
    assert_eq!(
        settings["54321"]["index"]["username"],
        serde_json::json!("temp")
    );

    // The original refuses a request without an identifier of the account.
    let response = http_post(
        server.local_addr,
        "/efbx/settings/createuser",
        &[("X-EFBX-Access", &token)],
        b"   ",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Invalid or missing user ID.")
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn publishes_the_custom_background_of_the_pilot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    // The original answers the request with an error when the pilot never
    // chose a background.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/image/get",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 404);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("custom_background_not_found")
    );

    let images = app_data.join("img");
    fs::create_dir_all(&images).expect("create the folder of the background");
    fs::write(
        images.join("bg.json"),
        r#"{"image":"data:image/png;base64,AA=="}"#,
    )
    .expect("write the background of the pilot");

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/image/get",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_eq!(
        response.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        r#"{"image":"data:image/png;base64,AA=="}"#
    );

    let _ = fs::remove_dir_all(&app_data);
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

#[test]
fn counts_the_usage_of_the_applications_only_with_the_consent() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);
    let origin = format!("http://{}", server.local_addr);

    // The original answers the route without counting anything when the
    // pilot did not agree to the collection of the usage.
    let response = http_post(
        server.local_addr,
        "/efbx/analytics/app-active",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", origin.as_str()),
            ("Content-Type", "application/json"),
        ],
        br#"{"appID":"eBrief","source":"openApp"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));

    fs::write(
        app_data.join("PrivacyConsent.json"),
        r#"{"aggregateUsage":true}"#,
    )
    .expect("write the consent of the privacy");

    // The original refuses a body that it cannot read.
    let response = http_post(
        server.local_addr,
        "/efbx/analytics/app-active",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", origin.as_str()),
            ("Content-Type", "application/json"),
        ],
        b"not json",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));

    // The original counts the opening of the application.
    let response = http_post(
        server.local_addr,
        "/efbx/analytics/app-active",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", origin.as_str()),
            ("Content-Type", "application/json"),
        ],
        br#"{"appID":"eBrief","source":"openApp"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn publishes_the_logo_of_an_airline() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original refuses an identifier that is not three letters or digits.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/airlines/logo?icao=EUROPE",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["found"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("invalid_icao"));

    let service = MockOrigin::start(vec![MockAnswer::json(
        "GET",
        "/get/airlineLogo.php",
        200,
        r#"{"success":true,"found":false,"icao":"DLH","mimeType":"image/png","base64":""}"#,
    )]);
    server.set_airline_logo_url(Some(format!(
        "http://{}/get/airlineLogo.php",
        service.address
    )));

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/airlines/logo?icao=DLH",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["found"], serde_json::json!(false));

    let requests = service.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET /get/airlineLogo.php?icao=DLH"));

    server.shutdown();
}

#[test]
fn reports_the_failure_of_the_service_of_the_logos() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original answers the failure of the service when it may not reach it.
    server.set_airline_logo_url(Some("http://127.0.0.1:1/get/airlineLogo.php".to_owned()));
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/airlines/logo?icao=DLH",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["found"], serde_json::json!(false));
    assert_eq!(body["icao"], serde_json::json!("DLH"));
    assert_eq!(
        body["error"],
        serde_json::json!("airline_logo_service_unavailable")
    );

    server.shutdown();
}

#[test]
fn publishes_the_state_of_the_capture_of_vpilot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/audio/vpilot-capture/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["mode"], serde_json::json!("process-loopback"));
    assert_eq!(body["targetProcess"], serde_json::json!("vPilot.exe"));
    assert_eq!(body["captureRunning"], serde_json::json!(false));
    assert_eq!(body["available"], serde_json::json!(false));
    assert!(body["helperPath"].is_string());
    assert!(body["targetProcessId"].is_null());

    // The original refuses the restart of the capture when vPilot does not
    // run, and it reports the reason of the failure.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/audio/vpilot-capture/restart",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 404);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["started"], serde_json::json!(false));

    // The original answers the transmission of vPilot only when it recorded
    // one.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/audio/last-transmission",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 404);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "No vPilot transmission has been recorded yet."
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn publishes_the_transmission_of_vpilot_that_it_recorded() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let audio = app_data.join("cache").join("audio");
    fs::create_dir_all(&audio).expect("create the folder of the audio");
    let transmission = audio.join("last-transmission.wav");

    // The original clears the transmission that it recorded when its monitor
    // starts and when vPilot does not run, so the test writes the file again
    // until the route serves it.
    let mut response = None;
    for _ in 0..20 {
        fs::write(&transmission, b"RIFF-wave").expect("write the transmission");
        response = Some(http_request(
            server.local_addr,
            "GET",
            "/efbx/audio/last-transmission",
            &[("X-EFBX-Access", &token)],
        ));
        if response.as_ref().is_some_and(|answer| answer.status == 200) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let response = response.expect("the answer of the route");
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("audio/wav"));
    assert_eq!(String::from_utf8_lossy(&response.body), "RIFF-wave");

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn names_the_flight_information_region_of_a_position() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original refuses a coordinate that it cannot read.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/fir/lookup?lat=north&lon=11.0",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("invalid_coordinates"));

    // The original refuses a coordinate that lies outside of the earth.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/fir/lookup?lat=120.0&lon=11.0",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);

    // The original names the region of Munich.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/fir/lookup?lat=48.3538&lon=11.7861",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["found"], serde_json::json!(true));
    assert_eq!(body["icao"], serde_json::json!("EDMM"));
    assert_eq!(body["name"], serde_json::json!("Munich FIR"));
    assert_eq!(body["displayName"], serde_json::json!("EDMM | Munich FIR"));

    server.shutdown();
}

#[test]
fn refuses_the_code_of_the_application_of_the_mobile_phone_without_a_session() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/mobile-app/qr",
        &[("X-EFBX-Access", &token)],
        br#"{"platform":"ios"}"#,
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("not_signed_in"));

    server.shutdown();
}

#[test]
fn publishes_the_code_of_the_application_of_the_mobile_phone() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    // The original refuses a platform that it does not know.
    let response = http_post(
        server.local_addr,
        "/efbx/mobile-app/qr",
        &[("X-EFBX-Access", &token)],
        br#"{"platform":"windows"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_platform"));

    let service = MockOrigin::start(vec![MockAnswer::json(
        "POST",
        "/",
        200,
        r#"{"url":"http://__ADDRESS__/?action=mobile-scan&t=token"}"#,
    )]);
    server.set_mobile_qr_portal(Some(format!("http://{}", service.address)));

    // The original only accepts an address of the portal of the account that
    // uses the secure protocol.
    let response = http_post(
        server.local_addr,
        "/efbx/mobile-app/qr",
        &[("X-EFBX-Access", &token)],
        br#"{"platform":"ios"}"#,
    );
    assert_eq!(response.status, 502);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("invalid_mobile_qr_response")
    );

    server.shutdown();
}

#[test]
fn refuses_the_restart_of_the_flight_without_a_plan_of_simbrief() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_post(
        server.local_addr,
        "/efbx/flights/current/restart-from-simbrief",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 409);
    assert_eq!(
        response.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("simbrief_plan_not_cached"));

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

#[test]
fn writes_the_flight_of_the_pilot_into_the_logbook() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_airport_lookup(tracked_flight_airports());
    let token = shell_token(&server);

    let start = SystemTime::now() - Duration::from_secs(7_200);
    fly_the_flight_of_the_pilot(&server, start);

    // The connector keeps the flight of the pilot when it ends.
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

    // The original writes the flight of the pilot into the logbook of the
    // account when the flight ends.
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
    let entry = &entries[0];
    assert_eq!(
        entry["notes"],
        serde_json::json!(format!("trackedFlightId:{flight_id}"))
    );
    assert_eq!(entry["departure"], serde_json::json!("EDMM"));
    assert_eq!(entry["arrival"], serde_json::json!("EDDF"));
    assert_eq!(entry["aircraftType"], serde_json::json!("A320"));
    assert_eq!(entry["role"], serde_json::json!("PIC"));
    assert_eq!(entry["captain"], serde_json::json!("Self"));
    assert_eq!(entry["engine"], serde_json::json!("ME"));
    assert_eq!(entry["landings"], serde_json::json!(1));
    assert_eq!(entry["night"], serde_json::json!(0.0));
    assert!(!entry["routePolyline"]
        .as_str()
        .unwrap_or_default()
        .is_empty());
    assert!(entry["outZ"].as_str().unwrap_or_default().contains(':'));
    assert!(entry["inZ"].as_str().unwrap_or_default().contains(':'));

    // The original never writes the same flight of the pilot twice.
    publish_moment(
        &server,
        start + Duration::from_secs(1_380),
        FRANKFURT,
        0.0,
        0.0,
        true,
        vec![false, false],
    );
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/logbook",
        &[("X-EFBX-Access", &token)],
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid logbook JSON");
    assert_eq!(
        body.as_array().expect("the entries of the logbook").len(),
        1
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn writes_the_flight_that_the_pilot_restarts_into_the_logbook() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    write_simbrief_settings(&app_data, "42", "pilot");
    server.set_app_data_root(Some(app_data.clone()));
    server.set_airport_lookup(tracked_flight_airports());
    let service = MockSimBrief::start(SIMBRIEF_PLAN_JSON, SIMBRIEF_PLAN_XML);
    server.set_simbrief_fetcher_url(Some(format!(
        "http://{}/api/xml.fetcher.php",
        service.address
    )));
    let token = shell_token(&server);

    // The original downloads the plan of the pilot before it restarts the
    // tracked flight.
    let refresh = http_post(
        server.local_addr,
        "/efbx/simbrief/refresh",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(
        refresh.status,
        200,
        "{}",
        String::from_utf8_lossy(&refresh.body)
    );

    // The aircraft of the pilot takes off near Munich.
    let now = SystemTime::now();
    let start = now - Duration::from_secs(60);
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
        start + Duration::from_secs(7),
        MUNICH,
        1_000.0,
        250.0,
        false,
        vec![true, true],
    );
    publish_moment(
        &server,
        start + Duration::from_secs(9),
        MUNICH,
        3_000.0,
        280.0,
        false,
        vec![true, true],
    );
    publish_moment(
        &server,
        now,
        (MUNICH.0 + 0.05, MUNICH.1),
        5_000.0,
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
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid flight JSON");
    let previous_flight_id = body["Id"]
        .as_str()
        .expect("the identifier of the flight")
        .to_owned();

    let response = http_post(
        server.local_addr,
        "/efbx/flights/current/restart-from-simbrief",
        &[("X-EFBX-Access", &token)],
        br#"{"requestId":"plan-42"}"#,
    );
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(
        body["previousFlightId"],
        serde_json::json!(previous_flight_id)
    );
    assert_eq!(body["previousFlightLogged"], serde_json::json!(true));
    assert_eq!(body["departure"], serde_json::json!("EDDF"));
    assert_eq!(body["arrival"], serde_json::json!("EGLL"));

    // The original writes the flight that ended into the logbook of the
    // account before it starts the new flight.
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
        serde_json::json!(format!("trackedFlightId:{previous_flight_id}"))
    );
    assert_eq!(
        entries[0]["remarks"],
        serde_json::json!("Flight break - new SimBrief plan")
    );
    assert_eq!(entries[0]["departure"], serde_json::json!("EDMM"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

/// The path of the recovery file of the flight of the pilot.
fn recovery_file(app_data: &Path) -> PathBuf {
    app_data.join("Flights").join("current_flight_state.json")
}

/// The path of the file of the flight that the presence of the pilot keeps.
fn presence_file(app_data: &Path) -> PathBuf {
    app_data
        .join("Flights")
        .join("last_presence_flight_state.json")
}

#[test]
fn keeps_the_flight_that_ended_for_the_presence_of_the_pilot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_airport_lookup(tracked_flight_airports());

    let start = SystemTime::now() - Duration::from_secs(7_200);
    fly_the_flight_of_the_pilot(&server, start);

    // The original keeps the flight that ended in its own file, so that the
    // presence of the pilot still names the flight while the pilot does not
    // fly.
    let path = presence_file(&app_data);
    assert!(path.exists(), "the presence file of the flight exists");
    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).expect("read the presence file"))
            .expect("valid presence file JSON");
    assert_eq!(
        document["OutIcao"],
        serde_json::json!("EDMM"),
        "the presence file names the airport of the departure"
    );
    assert_eq!(
        document["InIcao"],
        serde_json::json!("EDDF"),
        "the presence file names the airport of the arrival"
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn publishes_the_presence_of_the_pilot_in_the_service() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;

    // The service of the presence accepts one connection and reads the first
    // frame of the pilot.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind the service of the presence");
    let address = listener.local_addr().expect("the address of the service");
    let recorded = Arc::new(std::sync::Mutex::new(None::<String>));
    let captured = Arc::clone(&recorded);
    let service = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the runtime of the service");
        runtime.block_on(async move {
            let (stream, _) = listener.accept().expect("accept the connection");
            stream
                .set_nonblocking(true)
                .expect("the stream of the service is not blocking");
            let stream =
                tokio::net::TcpStream::from_std(stream).expect("the stream of the service");
            let mut websocket = tokio_tungstenite::accept_async(stream)
                .await
                .expect("the handshake of the presence");
            if let Some(Ok(Message::Text(text))) = websocket.next().await {
                if let Ok(mut captured) = captured.lock() {
                    *captured = Some(text.to_string());
                }
            }
            // The original keeps the connection open until it closes it.
            let _ = websocket.close(None).await;
        });
    });

    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    server.set_presence_url(Some(format!("ws://{address}/ws")));
    server
        .apply_session(&premium_session(), &[])
        .expect("apply the session of the account");

    // The original publishes the state of the pilot as soon as the connection
    // is open.
    let mut payload = None;
    for _ in 0..120 {
        if let Ok(recorded) = recorded.lock() {
            if let Some(text) = recorded.clone() {
                payload = Some(text);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    service.join().expect("the service of the presence stops");

    let payload = payload.expect("the service of the presence received the state");
    let document: serde_json::Value = serde_json::from_str(&payload).expect("valid presence JSON");
    assert_eq!(document["type"], serde_json::json!("presence_update"));
    assert!(document["sentAtUtc"].is_string());
    assert!(document["simRunning"].is_boolean());
    assert_eq!(
        document["profile"]["isPremium"],
        serde_json::json!(true),
        "the presence names the account of the pilot"
    );
    assert!(document["flightState"].is_object());
    assert!(document["position"].is_object());
    assert!(document["flight"].is_object());

    server.shutdown();
}

#[test]
fn refreshes_the_flight_of_the_presence_when_the_pilot_corrects_the_logbook() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_airport_lookup(tracked_flight_airports());
    let token = shell_token(&server);

    let start = SystemTime::now() - Duration::from_secs(7_200);
    fly_the_flight_of_the_pilot(&server, start);

    // The original writes the flight of the pilot into the logbook of the
    // account when the flight ends.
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
    let entry = entries.first().expect("the entry of the flight");
    let entry_id = entry["id"].as_str().expect("the identifier of the entry");

    // The original copies the corrections of the pilot into the flight that
    // the presence keeps.
    let response = http_post(
        server.local_addr,
        "/efbx/flights/updatelogbook",
        &[("X-EFBX-Access", &token)],
        format!(
            r#"{{"id":"{entry_id}","location":"logbook","flightNo":"EFB42","registration":"D-AEFB","departure":"EDDM","arrival":"EDDK"}}"#
        )
        .as_bytes(),
    );
    assert_eq!(response.status, 200);

    let path = presence_file(&app_data);
    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).expect("read the presence file"))
            .expect("valid presence file JSON");
    assert_eq!(
        document["OutIcao"],
        serde_json::json!("EDDM"),
        "the presence file carries the airport of the departure"
    );
    assert_eq!(
        document["InIcao"],
        serde_json::json!("EDDK"),
        "the presence file carries the airport of the arrival"
    );
    assert_eq!(
        document["UserFlightNo"],
        serde_json::json!("EFB42"),
        "the presence file carries the flight number of the pilot"
    );
    assert_eq!(
        document["UserTailNumber"],
        serde_json::json!("D-AEFB"),
        "the presence file carries the registration of the aircraft"
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn forgets_the_flight_of_the_presence_when_a_new_flight_starts() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    server.set_airport_lookup(tracked_flight_airports());

    let start = SystemTime::now() - Duration::from_secs(7_200);
    fly_the_flight_of_the_pilot(&server, start);
    let path = presence_file(&app_data);
    assert!(path.exists(), "the presence file of the flight exists");

    // The original removes the file of the presence when the pilot starts
    // the push-back of a new flight.
    let again = start + Duration::from_secs(10_000);
    publish_moment(&server, again, MUNICH, 0.0, 0.0, true, vec![true, true]);
    publish_moment(
        &server,
        again + Duration::from_secs(1),
        MUNICH,
        0.0,
        10.0,
        true,
        vec![true, true],
    );
    publish_moment(
        &server,
        again + Duration::from_secs(6),
        MUNICH,
        0.0,
        10.0,
        true,
        vec![true, true],
    );

    assert!(!path.exists(), "the presence file of the flight is gone");
    assert!(
        !path.with_extension("json.bak").exists(),
        "the backup of the presence file is gone"
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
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

/// The pack of the airspaces of the United Kingdom that the mock of the
/// service of the tiles serves.
fn test_airspace_pack() -> &'static str {
    r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"type":"CTR","name":"Test airspace","lowerLimit":"SFC","upperLimit":"FL180"},"geometry":{"type":"Polygon","coordinates":[[[0.0,0.0],[0.0,10.0],[10.0,10.0],[10.0,0.0],[0.0,0.0]]]}},
        {"type":"Feature","properties":{"type":"FIR"},"geometry":{"type":"Polygon","coordinates":[[[20.0,20.0],[20.0,30.0],[30.0,30.0],[30.0,20.0],[20.0,20.0]]]}}
    ]}"#
}

/// A session of an account that holds the key that encrypts the packs of the
/// airspaces.
fn airspace_session() -> AuthenticatedSession {
    AuthenticatedSession {
        aes_key_base64: Some(test_archive_key_base64()),
        ..test_session()
    }
}

#[test]
fn publishes_the_packs_of_the_airspaces() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    for path in [
        "/efbx/airspaces",
        "/efbx/airspaces/list",
        "/efbx/airspaces/status",
    ] {
        let response = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
        assert_eq!(response.status, 200, "the route {path} answers");
        assert_eq!(
            response.header("content-type"),
            Some("application/json; charset=utf-8")
        );
        assert_eq!(
            response.header("cache-control"),
            Some("no-store, no-cache, must-revalidate, max-age=0")
        );
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        assert_eq!(body["ready"], serde_json::json!(false));
        assert_eq!(body["refreshing"], serde_json::json!(false));
        assert!(body["airacCycle"].is_string());
        let packs = body["packs"]
            .as_array()
            .expect("the packs of the airspaces");
        assert_eq!(packs.len(), 5, "the original serves five packs");
        assert_eq!(packs[0]["id"], serde_json::json!("gb_asp"));
        assert_eq!(packs[0]["name"], serde_json::json!("United Kingdom"));
        assert_eq!(packs[0]["fileName"], serde_json::json!("gb_asp.geojson"));
        assert_eq!(packs[0]["url"], serde_json::json!("/efbx/airspaces/gb_asp"));
        assert_eq!(packs[0]["ready"], serde_json::json!(false));
        assert_eq!(packs[0]["filterVersion"], serde_json::json!(0));
        assert_eq!(packs[0]["cacheBytes"], serde_json::json!(0));
        assert_eq!(packs[4]["id"], serde_json::json!("us_asp"));
    }

    server.shutdown();
}

#[test]
fn refuses_a_pack_of_the_airspaces_that_it_does_not_know() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/airspaces/zz_asp",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 404);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("airspace_pack_not_found"));

    server.shutdown();
}

#[test]
fn answers_that_the_pack_of_the_airspaces_is_not_ready() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/airspaces/gb_asp",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 503);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("airspace_pack_not_ready"));
    assert_eq!(body["pack"], serde_json::json!("gb_asp"));

    server.shutdown();
}

#[test]
fn downloads_the_pack_of_the_airspaces_and_serves_it() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::bytes(
        "GET",
        "/airspaces/gb_asp.geojson",
        200,
        "application/geo+json",
        test_airspace_pack().as_bytes(),
    )]);
    server.set_tiles_origin(Some(format!("http://{}/", service.address)));
    server
        .apply_session(&airspace_session(), &[])
        .expect("apply the session of the account");

    // The original downloads the packs of the airspaces in the background.
    let mut ready = false;
    let mut last = serde_json::Value::Null;
    for _ in 0..200 {
        let response = http_request(
            server.local_addr,
            "GET",
            "/efbx/airspaces",
            &[("X-EFBX-Access", &token)],
        );
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        last = body.clone();
        let packs = body["packs"]
            .as_array()
            .expect("the packs of the airspaces");
        if packs.iter().any(|pack| {
            pack["id"] == serde_json::json!("gb_asp") && pack["ready"] == serde_json::json!(true)
        }) {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        ready,
        "the original downloads the pack of the airspaces: {last} requests: {:?}",
        service.requests()
    );

    let requests = service.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.starts_with("GET /airspaces/gb_asp.geojson?airac=")),
        "the original asks the service of the tiles for the pack: {requests:?}"
    );

    // The original keeps the pack in an encrypted cache of its own.
    let cache = app_data.join("cache").join("airspaces").join("gb_asp.dat");
    assert!(cache.is_file(), "the cache of the pack exists");
    let bytes = fs::read(&cache).expect("read the cache of the pack");
    assert_eq!(&bytes[..4], b"EFBX");
    assert_eq!(bytes[4], 1);

    // The original serves the pack as a document of GeoJSON.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/airspaces/gb_asp",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("content-type"),
        Some("application/geo+json; charset=utf-8")
    );
    let document: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid GeoJSON");
    let features = document["features"]
        .as_array()
        .expect("the features of the pack");
    assert_eq!(
        features.len(),
        1,
        "the original removes the clutter of the map"
    );
    assert_eq!(
        features[0]["properties"]["name"],
        serde_json::json!("Test airspace")
    );

    // The original serves only the features of the box of the query.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/airspaces/gb_asp?bbox=20,20,30,30",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let document: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid GeoJSON");
    assert_eq!(
        document["features"].as_array().map(Vec::len),
        Some(0),
        "the box of the query holds no feature of the pack"
    );

    // The original refuses a box that it cannot read.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/airspaces/gb_asp?bbox=1,2,3",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_airspace_bbox"));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn reads_the_airspaces_of_a_point_out_of_the_cache() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::bytes(
        "GET",
        "/airspaces/gb_asp.geojson",
        200,
        "application/geo+json",
        test_airspace_pack().as_bytes(),
    )]);
    server.set_tiles_origin(Some(format!("http://{}/", service.address)));
    server
        .apply_session(&airspace_session(), &[])
        .expect("apply the session of the account");

    let mut ready = false;
    for _ in 0..200 {
        let response = http_request(
            server.local_addr,
            "GET",
            "/efbx/airspaces/gb_asp",
            &[("X-EFBX-Access", &token)],
        );
        if response.status == 200 {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(ready, "the original downloads the pack of the airspaces");

    // The original finds the airspace that holds the place of the question.
    let response = http_post(
        server.local_addr,
        "/efbx/airspaces/query",
        &[("X-EFBX-Access", &token)],
        br#"{"mode":"point","point":[5.0,5.0]}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["matchedFeatureCount"], serde_json::json!(1));
    assert_eq!(
        body["geoJson"]["type"],
        serde_json::json!("FeatureCollection")
    );
    let features = body["geoJson"]["features"]
        .as_array()
        .expect("the features of the answer");
    assert_eq!(features.len(), 1);
    assert_eq!(
        features[0]["properties"]["name"],
        serde_json::json!("Test airspace")
    );

    // The original finds nothing when the place lies outside of the airspace.
    let response = http_post(
        server.local_addr,
        "/efbx/airspaces/query",
        &[("X-EFBX-Access", &token)],
        br#"{"mode":"point","point":[50.0,50.0]}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["matchedFeatureCount"], serde_json::json!(0));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_query_of_the_airspaces_that_it_cannot_read() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original refuses a body that it cannot read.
    let response = http_post(
        server.local_addr,
        "/efbx/airspaces/query",
        &[("X-EFBX-Access", &token)],
        b"not json",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("invalid_airspace_query"));

    // The original refuses the mode of the question that it does not know.
    let response = http_post(
        server.local_addr,
        "/efbx/airspaces/query",
        &[("X-EFBX-Access", &token)],
        br#"{"mode":"other"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("unsupported_airspace_query_mode")
    );

    // The original refuses a place that lies outside of the world.
    let response = http_post(
        server.local_addr,
        "/efbx/airspaces/query",
        &[("X-EFBX-Access", &token)],
        br#"{"mode":"point","point":[200.0,5.0]}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_airspace_query"));

    server.shutdown();
}

/// A picture of PNG that the tests may send to the connector.
fn test_picture() -> Vec<u8> {
    let picture = image::RgbaImage::new(8, 8);
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(picture)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("encode the test picture");
    bytes
}

/// The settings of an account that holds an access code.
fn account_settings(app_data: &Path) {
    fs::write(
        app_data.join("Settings.json"),
        br#"{"root":{"accessCode":"stored-access-token","loggedInUserID":"12345"}}"#,
    )
    .expect("write the settings file");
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
fn validates_and_renews_the_token_of_vatsim() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![
        MockAnswer::json(
            "POST",
            "/token",
            200,
            r#"{"access_token":"fresh-access","refresh_token":"fresh-refresh"}"#,
        ),
        MockAnswer::json("GET", "/user", 200, r#"{"id":4321,"name":"Test Pilot"}"#),
    ]);
    server.set_vatsim_endpoints(
        Some(format!("http://{}/token", service.address)),
        Some(format!("http://{}/user", service.address)),
    );

    // The original refuses the validation without a token.
    let response = http_post(
        server.local_addr,
        "/oauth/vatsim/validate",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["valid"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("missing_access_token"));

    // The original asks the service of VATSIM for the profile of the pilot.
    let response = http_post(
        server.local_addr,
        "/oauth/vatsim/validate",
        &[("X-EFBX-Access", &token)],
        br#"{"accessToken":"pilot-token"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["valid"], serde_json::json!(true));
    assert_eq!(body["user"]["id"], serde_json::json!(4321));
    let requests = service.requests();
    assert!(
        requests.iter().any(|request| request
            .to_ascii_lowercase()
            .contains("authorization: bearer pilot-token")),
        "the requests: {requests:?}"
    );

    // The original refuses the renewal without a token of renewal.
    let response = http_post(
        server.local_addr,
        "/oauth/vatsim/refresh",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("missing_refresh_token"));

    // The original renews the token of VATSIM and asks again for the profile.
    let response = http_post(
        server.local_addr,
        "/oauth/vatsim/refresh",
        &[("X-EFBX-Access", &token)],
        br#"{"refreshToken":"old-refresh"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["accessToken"], serde_json::json!("fresh-access"));
    assert_eq!(body["refreshToken"], serde_json::json!("fresh-refresh"));
    assert_eq!(body["user"]["id"], serde_json::json!(4321));
    let requests = service.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("grant_type=refresh_token")),
        "the requests: {requests:?}"
    );

    // The original forgets the connection of VATSIM.
    let response = http_post(
        server.local_addr,
        "/efbx/vatsim/disconnect",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["connected"], serde_json::json!(false));

    server.shutdown();
}

#[test]
fn forgets_the_connection_of_vatsim_when_the_renewal_fails() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::bytes(
        "POST",
        "/token",
        500,
        "text/plain",
        b"the token expired",
    )]);
    server.set_vatsim_endpoints(
        Some(format!("http://{}/token", service.address)),
        Some(format!("http://{}/user", service.address)),
    );

    // The original forgets the connection of VATSIM and answers that it did.
    let response = http_post(
        server.local_addr,
        "/oauth/vatsim/refresh",
        &[("X-EFBX-Access", &token)],
        br#"{"refreshToken":"expired-refresh"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("refresh_failed"));
    assert_eq!(body["cleared"], serde_json::json!(true));

    server.shutdown();
}

#[test]
fn changes_the_name_of_the_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    account_settings(&app_data);
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::json(
        "POST",
        "/updateUsername.php",
        200,
        r#"{"success":true,"username":"new_name"}"#,
    )]);
    server.set_user_profile_origin(Some(format!("http://{}/", service.address)));

    // The original refuses a name that it may not use.
    let response = http_post(
        server.local_addr,
        "/efbx/settings/username",
        &[("X-EFBX-Access", &token)],
        br#"{"username":"a"}"#,
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(body["error"], serde_json::json!("invalid_username"));

    // The original asks the backend of efbX for the new name of the account.
    let response = http_post(
        server.local_addr,
        "/efbx/settings/username",
        &[("X-EFBX-Access", &token)],
        br#"{"username":"new_name"}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["username"], serde_json::json!("new_name"));
    let requests = service.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("username=new_name")),
        "the requests: {requests:?}"
    );
    assert!(
        requests.iter().any(|request| request
            .to_ascii_lowercase()
            .contains("authorization: bearer stored-access-token")),
        "the requests: {requests:?}"
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn keeps_the_picture_of_the_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    account_settings(&app_data);
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::json(
        "POST",
        "/updateProfileImage.php",
        200,
        r#"{"success":true}"#,
    )]);
    server.set_user_profile_origin(Some(format!("http://{}/", service.address)));

    // The original refuses the body without a picture.
    let response = http_post(
        server.local_addr,
        "/efbx/settings/profileimage",
        &[("X-EFBX-Access", &token)],
        b"{}",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("missing_or_oversized_image")
    );

    // The original cuts the picture of the account to a square of a hundred
    // pixels and asks the backend of efbX to keep it.
    let data_url = format!("data:image/png;base64,{}", BASE64.encode(test_picture()));
    let request = serde_json::json!({ "dataUrl": data_url }).to_string();
    let response = http_post(
        server.local_addr,
        "/efbx/settings/profileimage",
        &[("X-EFBX-Access", &token)],
        request.as_bytes(),
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["width"], serde_json::json!(100));
    assert_eq!(body["height"], serde_json::json!(100));
    assert_eq!(body["mimeType"], serde_json::json!("image/png"));
    assert!(
        body["userImg"]
            .as_str()
            .is_some_and(|picture| picture.starts_with("iVBOR")),
        "the picture of the account"
    );
    let requests = service.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("userImg=iVBOR")),
        "the requests: {requests:?}"
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn uploads_the_background_of_the_pilot() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    // The original refuses the body that holds no picture.
    let response = http_post(
        server.local_addr,
        "/efbx/image/upload",
        &[("X-EFBX-Access", &token), ("Content-Type", "image/png")],
        b"",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("missing_image_data"));

    // The original refuses the body of another kind.
    let response = http_post(
        server.local_addr,
        "/efbx/image/upload",
        &[("X-EFBX-Access", &token), ("Content-Type", "text/plain")],
        b"hello",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("unsupported_upload_content_type")
    );

    // The original refuses the bytes that are not a picture.
    let response = http_post(
        server.local_addr,
        "/efbx/image/upload",
        &[("X-EFBX-Access", &token), ("Content-Type", "image/png")],
        b"not a picture",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("unsupported_image_type"));

    // The original keeps the picture of the background.
    let response = http_post(
        server.local_addr,
        "/efbx/image/upload",
        &[
            ("X-EFBX-Access", &token),
            ("Content-Type", "image/png"),
            ("X-File-Name", "sky.png"),
        ],
        &test_picture(),
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["backgroundImg"], serde_json::json!("custom"));
    assert_eq!(body["fileName"], serde_json::json!("sky.png"));
    assert_eq!(body["mimeType"], serde_json::json!("image/png"));

    // The original keeps the picture in the file of the background.
    let stored: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(app_data.join("img").join("bg.json")).expect("read the background"),
    )
    .expect("valid background JSON");
    assert_eq!(stored["fileName"], serde_json::json!("sky.png"));
    assert_eq!(stored["mimeType"], serde_json::json!("image/png"));
    assert!(stored["dataUrl"]
        .as_str()
        .is_some_and(|data| data.starts_with("data:image/png;base64,")));

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn shows_the_picture_of_the_aircraft() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::json(
        "POST",
        "/planespotters.php",
        200,
        r#"{"success":true,"image_src":"https://cdn.planespotters.net/photo.jpg","photographer":"A Photographer"}"#,
    )]);
    server.set_aircraft_image_origin(Some(format!(
        "http://{}/planespotters.php",
        service.address
    )));

    // The original writes the registration without its spaces and its dashes.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/aircraft/image?registration=g-abcd",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    assert_eq!(body["source"], serde_json::json!("planespotters"));
    assert_eq!(body["regNo"], serde_json::json!("GABCD"));
    assert_eq!(
        body["image_src"],
        serde_json::json!("https://cdn.planespotters.net/photo.jpg")
    );
    assert_eq!(
        body["thumbnail_large"]["src"],
        serde_json::json!("https://cdn.planespotters.net/photo.jpg")
    );
    assert_eq!(body["photographer"], serde_json::json!("A Photographer"));
    let requests = service.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("dataReg=GABCD")),
        "the requests: {requests:?}"
    );

    // The original refuses a registration that it does not know.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/aircraft/image?registration=!!",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_registration"));

    server.shutdown();
}

#[test]
fn publishes_the_table_of_the_scores_of_the_game() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![
        MockAnswer::json(
            "GET",
            "/flappybirdLeaderboard.php",
            200,
            r#"{"scores":[{"userID":12345,"score":42}]}"#,
        ),
        MockAnswer::json(
            "POST",
            "/flappybirdStoreScore.php",
            200,
            r#"{"stored":true}"#,
        ),
    ]);
    server.set_flappybird_origins(
        Some(format!("http://{}/", service.address)),
        Some(format!("http://{}/", service.address)),
    );

    // The original publishes the table of the scores as the service gives it.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flappybird/leaderboard?userID=12345",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["scores"][0]["score"], serde_json::json!(42));

    // The original refuses an identifier of the account that it does not know.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flappybird/leaderboard?userID=abc",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_user_id"));

    // The original stores the score of the pilot.
    let response = http_post(
        server.local_addr,
        "/efbx/flappybird/storescore",
        &[("X-EFBX-Access", &token)],
        br#"{"userID":12345,"score":42}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["stored"], serde_json::json!(true));
    let requests = service.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("score=42") && request.contains("userID=12345")),
        "the requests: {requests:?}"
    );

    // The original refuses a score without an account.
    let response = http_post(
        server.local_addr,
        "/efbx/flappybird/storescore",
        &[("X-EFBX-Access", &token)],
        br#"{"score":42}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "Missing or invalid userID or score"
    );

    server.shutdown();
}

#[test]
fn reports_the_removed_navigation_data_of_the_trial() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    for path in [
        "/efbx/lido/waypoints",
        "/efbx/lido/waypoints/status",
        "/efbx/lido/navaids",
        "/efbx/lido/navaids/status",
    ] {
        let response = http_request(server.local_addr, "GET", path, &[("X-EFBX-Access", &token)]);
        assert_eq!(response.status, 410, "{path}");
        let body: serde_json::Value =
            serde_json::from_slice(&response.body).expect("valid answer JSON");
        assert_eq!(
            body["error"],
            serde_json::json!("Trial navigation data has been removed."),
            "{path}"
        );
    }

    server.shutdown();
}

#[test]
fn publishes_the_scenery_that_is_installed() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original publishes the snapshot of the scenery that it knows.
    let response = http_request(
        server.local_addr,
        "GET",
        "/scenery/installed",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert!(body["Success"].is_boolean());
    assert_eq!(body["Count"], serde_json::json!(0));
    assert!(body["Items"].as_array().is_some());

    // The original reads the folders of the simulators again.
    let response = http_request(
        server.local_addr,
        "GET",
        "/scenery/installed/rescan",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert!(body["Reason"].is_string());
    assert!(body["ScannedAtUtc"].is_string());

    server.shutdown();
}

#[test]
fn opens_the_local_windy_map_forecast_page() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    account_settings(&app_data);
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    // The map route is restricted to a frame of its own frontend.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/windy/embed",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 403);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("efbx_iframe_required"));

    // WindyPLUS opens the locally installed map page.
    let referer = format!("http://{}/", server.local_addr);
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/windy/embed",
        &[
            ("X-EFBX-Access", &token),
            ("Referer", &referer),
            ("Sec-Fetch-Site", "same-origin"),
            ("Sec-Fetch-Dest", "iframe"),
        ],
    );
    assert_eq!(response.status, 302);
    assert_eq!(
        response.header("location"),
        Some("/windyPRO/main.html?v=20261119.2")
    );

    // The route preserves a valid map build version.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/windy/embed?v=20260101.7",
        &[
            ("X-EFBX-Access", &token),
            ("Referer", &referer),
            ("Sec-Fetch-Site", "same-origin"),
            ("Sec-Fetch-Dest", "iframe"),
        ],
    );
    assert_eq!(response.status, 302);
    assert_eq!(
        response.header("location"),
        Some("/windyPRO/main.html?v=20260101.7")
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_local_windy_map_without_an_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let referer = format!("http://{}/", server.local_addr);
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/windy/embed",
        &[
            ("X-EFBX-Access", &token),
            ("Referer", &referer),
            ("Sec-Fetch-Site", "same-origin"),
            ("Sec-Fetch-Dest", "iframe"),
        ],
    );
    assert_eq!(response.status, 401);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("Not signed in"));

    server.shutdown();
}

#[test]
fn bootstraps_windy_map_forecast_from_the_authenticated_backend() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    account_settings(&app_data);
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);
    let backend = MockOrigin::start(vec![MockAnswer::json(
        "POST",
        "/windy/bootstrap",
        200,
        r#"{"success":true,"key":"test-windy-map-key"}"#,
    )]);
    server.set_windy_backend_url(Some(format!("http://{}", backend.address)));
    let origin = format!("http://{}", server.local_addr);

    let response = http_request(
        server.local_addr,
        "POST",
        "/bootstrap.php",
        &[("Origin", &origin), ("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], true);
    assert_eq!(body["key"], "test-windy-map-key");
    assert_eq!(response.header("cache-control"), Some("no-store"));

    let cross_origin = http_request(
        server.local_addr,
        "POST",
        "/bootstrap.php",
        &[
            ("Origin", "https://attacker.example"),
            ("X-EFBX-Access", &token),
        ],
    );
    assert_eq!(cross_origin.status, 403);

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn relays_the_connections_of_the_flights() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let app_data = test_app_data();
    account_settings(&app_data);
    server.set_app_data_root(Some(app_data.clone()));
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::json(
        "GET",
        "/connections.php",
        200,
        r#"{"connections":[{"flight":"BAW123"}]}"#,
    )]);
    server
        .set_flight_connections_origin(Some(format!("http://{}/connections.php", service.address)));

    // The original relays the answer of the backend of efbX unchanged.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flight/connections?airport=EGLL&arrivalUtc=2026-01-01T12:00:00Z",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("cache-control"),
        Some("private, max-age=300")
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["connections"][0]["flight"],
        serde_json::json!("BAW123")
    );
    let requests = service.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("airport=EGLL")
                && request.contains("minimumMinutes=60")
                && request.contains("windowMinutes=300")),
        "the requests: {requests:?}"
    );

    // The original refuses the airport that it does not know.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flight/connections?airport=EGLLL&arrivalUtc=2026-01-01T12:00:00Z",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);

    // The original refuses the moment that it cannot read.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flight/connections?airport=EGLL&arrivalUtc=the-morning",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);

    // The original accepts only the reading of the connections, so the access
    // policy of the original refuses the request of another method.
    let response = http_post(
        server.local_addr,
        "/efbx/flight/connections",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 403);
    assert_eq!(
        response.header("x-efbx-access-error"),
        Some("page_not_allowed")
    );

    let _ = fs::remove_dir_all(&app_data);
    server.shutdown();
}

#[test]
fn refuses_the_connections_of_the_flights_without_an_account() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/flight/connections?airport=EGLL&arrivalUtc=2026-01-01T12:00:00Z",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 401);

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

#[test]
fn answers_the_forecast_of_the_wind_of_the_legs() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    let service = MockOrigin::start(vec![MockAnswer::json(
        "GET",
        "/forecast",
        200,
        r#"[{"current":{"time":"2026-06-01T12:00","wind_speed_850hPa":10.0,"wind_direction_850hPa":270.0,"wind_speed_800hPa":20.0,"wind_direction_800hPa":280.0,"geopotential_height_850hPa":1500.0,"geopotential_height_800hPa":1900.0,"temperature_850hPa":288.0,"temperature_800hPa":285.0}}]"#,
    )]);
    server.set_open_meteo_origin(Some(format!("http://{}/forecast", service.address)));

    // The original asks Open-Meteo for the two levels of pressure that
    // surround the altitude of the leg.
    let response = http_post(
        server.local_addr,
        "/efbx/navigation/winds",
        &[("X-EFBX-Access", &token)],
        br#"{"legs":[{"latitude":51.5,"longitude":-0.1,"altitudeFeet":5000}]}"#,
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["ok"], serde_json::json!(true));
    assert_eq!(body["source"], serde_json::json!("Open-Meteo"));
    assert_eq!(body["units"], serde_json::json!("knots"));
    let result = &body["results"][0];
    assert_eq!(result["ok"], serde_json::json!(true));
    assert_eq!(result["index"], serde_json::json!(0));
    assert_eq!(result["lowerPressureHpa"], serde_json::json!(850));
    assert_eq!(result["upperPressureHpa"], serde_json::json!(800));
    assert_eq!(
        result["forecastTime"],
        serde_json::json!("2026-06-01T12:00")
    );
    assert!(result["windSpeedKnots"].as_f64().is_some());
    assert!(result["windDirectionRounded"].as_i64().is_some());
    let requests = service.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.contains("wind_speed_850hPa")
                && request.contains("wind_speed_800hPa")
                && request.contains("wind_speed_unit=kn")),
        "the requests: {requests:?}"
    );

    // The original refuses the legs that it may not answer.
    let response = http_post(
        server.local_addr,
        "/efbx/navigation/winds",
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

    server.shutdown();
}

#[test]
fn answers_the_cells_of_the_minimum_usable_altitudes() {
    let frontend = TestFrontend::create();
    let folder = frontend.root.join("routemanual").join("json");
    fs::create_dir_all(&folder).expect("create the folder of the grid");
    fs::write(
        folder.join("gridmora.json"),
        br#"[{"type":"table","name":"gridmora","data":[{"Latitude":"N51-00-00","Longitude":"W001-00-00","IdNum":"1234","alt1":"2500","alt2":"3000"}]}]"#,
    )
    .expect("write the table of the grid");
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original refuses the viewport that it cannot read.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/routemanual/grid-mora?west=-2&south=50",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("west, south, east and north are required")
    );

    // The original answers the cells of the grid and their labels.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/routemanual/grid-mora?west=-2&south=50&east=0&north=52",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("cache-control"),
        Some("private, max-age=300")
    );
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["count"], serde_json::json!(2));
    assert_eq!(
        body["cells"]["type"],
        serde_json::json!("FeatureCollection")
    );
    assert_eq!(
        body["labels"]["type"],
        serde_json::json!("FeatureCollection")
    );
    let cell = &body["cells"]["features"][0];
    assert_eq!(cell["properties"]["id"], serde_json::json!("1234-alt1"));
    assert_eq!(cell["properties"]["moraFeet"], serde_json::json!(2500));
    assert_eq!(cell["properties"]["moraMain"], serde_json::json!("2"));
    assert_eq!(cell["properties"]["moraSup"], serde_json::json!("5"));
    assert_eq!(cell["geometry"]["type"], serde_json::json!("Polygon"));

    server.shutdown();
}

#[test]
fn reports_the_grid_of_the_minimum_usable_altitudes_that_is_missing() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original answers that the table of the grid is not there.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/routemanual/grid-mora?west=-2&south=50&east=0&north=52",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 404);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("Grid MORA data is unavailable")
    );

    server.shutdown();
}

#[test]
fn opens_the_picker_of_the_files_of_the_frontend() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original writes the key of the picker into the page of the window.
    let index = http_request(server.local_addr, "GET", "/", &[("X-EFBX-Access", &token)]);
    let key = picker_key(&index);

    // The original refuses the request that does not carry the key.
    let response = http_post_to_authority(
        server.local_addr,
        "localhost:35810",
        "/efbx/desktop/upload-picker",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", "http://localhost:35810"),
            ("X-EFBX-Picker-Key", "0000"),
            ("X-EFBX-Picker-Kind", "profile"),
        ],
        b"",
    );
    assert_eq!(response.status, 403);

    // The original refuses the kind of the file that it does not know.
    let response = http_post_to_authority(
        server.local_addr,
        "localhost:35810",
        "/efbx/desktop/upload-picker",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", "http://localhost:35810"),
            ("X-EFBX-Picker-Key", &key),
            ("X-EFBX-Picker-Kind", "nothing"),
        ],
        b"",
    );
    assert_eq!(response.status, 400);

    // The original answers the cancellation of the pilot with the number 204.
    server.set_path_picker(Arc::new(FixedPathPicker { answer: None }));
    let response = http_post_to_authority(
        server.local_addr,
        "localhost:35810",
        "/efbx/desktop/upload-picker",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", "http://localhost:35810"),
            ("X-EFBX-Picker-Key", &key),
            ("X-EFBX-Picker-Kind", "profile"),
        ],
        b"",
    );
    assert_eq!(response.status, 204);

    // The original sends the file that the pilot chose.
    let chosen = test_app_data().join("chosen picture.png");
    fs::write(&chosen, test_picture()).expect("write the chosen file");
    server.set_path_picker(Arc::new(FixedPathPicker {
        answer: Some(chosen.clone()),
    }));
    let response = http_post_to_authority(
        server.local_addr,
        "localhost:35810",
        "/efbx/desktop/upload-picker",
        &[
            ("X-EFBX-Access", &token),
            ("Origin", "http://localhost:35810"),
            ("X-EFBX-Picker-Key", &key),
            ("X-EFBX-Picker-Kind", "profile"),
        ],
        b"",
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("image/png"));
    assert_eq!(
        response.header("x-efbx-file-name"),
        Some("chosen%20picture.png")
    );
    assert_eq!(response.body, test_picture());

    let _ = fs::remove_dir_all(chosen.parent().expect("the folder of the file"));
    server.shutdown();
}

#[test]
fn registers_the_live_activity_of_the_flight() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);
    let push_token = "a".repeat(64);

    // The original refuses the body that is not a document of JSON.
    let response = http_post(
        server.local_addr,
        "/efbx/liveactivity/register",
        &[("X-EFBX-Access", &token)],
        b"not json",
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("invalid_json"));

    // The original refuses the registration that it does not know.
    let request = serde_json::json!({
        "activityName": "OtherActivity",
        "flightId": "a-flight",
        "pushToken": push_token,
        "environment": "production",
    })
    .to_string();
    let response = http_post(
        server.local_addr,
        "/efbx/liveactivity/register",
        &[("X-EFBX-Access", &token)],
        request.as_bytes(),
    );
    assert_eq!(response.status, 400);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(
        body["error"],
        serde_json::json!("invalid_live_activity_registration")
    );

    // The original accepts only the registration of the flight that it follows.
    let request = serde_json::json!({
        "activityName": "EfbxFlightActivity",
        "flightId": "a-flight",
        "pushToken": push_token,
        "environment": "production",
    })
    .to_string();
    let response = http_post(
        server.local_addr,
        "/efbx/liveactivity/register",
        &[("X-EFBX-Access", &token)],
        request.as_bytes(),
    );
    assert_eq!(response.status, 409);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["error"], serde_json::json!("flight_mismatch"));

    // The original accepts the registration of the flight that it follows.
    server.publish_sim_state(
        FlightMoment {
            utc: SystemTime::now(),
            latitude: 51.47,
            longitude: -0.4543,
            altitude_ft: 0.0,
            ground_speed_kt: 0.0,
            on_ground: true,
            vertical_speed_fps: 0.0,
            engines_running: vec![true],
        }
        .state(),
    );
    let current = http_request(
        server.local_addr,
        "GET",
        "/efbx/flights/current",
        &[("X-EFBX-Access", &token)],
    );
    let current: serde_json::Value =
        serde_json::from_slice(&current.body).expect("valid flight JSON");
    let flight_id = current["Id"]
        .as_str()
        .expect("the identifier of the flight");
    let request = serde_json::json!({
        "activityName": "EfbxFlightActivity",
        "flightId": flight_id,
        "pushToken": push_token,
        "environment": "production",
        "airlineLogoPath": "file:///C:/efbX/logo.png",
        "aircraftIconPath": "file:///C:/efbX/aircraft.png",
    })
    .to_string();
    let response = http_post(
        server.local_addr,
        "/efbx/liveactivity/register",
        &[("X-EFBX-Access", &token)],
        request.as_bytes(),
    );
    assert_eq!(response.status, 202);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(true));
    let registration = server
        .live_activity_registration()
        .expect("the registration of the live activity");
    assert_eq!(registration.flight_id, flight_id);
    assert_eq!(registration.environment, "production");

    server.shutdown();
}

#[test]
fn refuses_the_development_taxi_in_without_a_flight() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original refuses the arrival that has no flight to arrive.
    let response = http_post(
        server.local_addr,
        "/efbx/dev/flights/taxi-in",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 409);
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert_eq!(body["success"], serde_json::json!(false));
    assert_eq!(
        body["error"],
        serde_json::json!("No active flight is being tracked.")
    );

    server.shutdown();
}

#[test]
fn publishes_the_diagnostics_of_the_memory() {
    let frontend = TestFrontend::create();
    let mut server = frontend.start();
    let token = shell_token(&server);

    // The original publishes the memory of the connector.
    let response = http_request(
        server.local_addr,
        "GET",
        "/efbx/diagnostics/memory",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&response.body).expect("valid answer JSON");
    assert!(body["capturedUtc"].is_string());
    assert!(body["note"].is_string());
    assert!(body["process"]["pid"].as_u64().is_some());
    assert!(body["process"]["workingSetBytes"].as_u64().is_some());
    assert!(body["process"]["privateMemoryBytes"].as_u64().is_some());
    assert!(body["process"]["virtualMemoryBytes"].as_u64().is_some());
    assert!(body["process"]["HandleCount"].as_u64().is_some());
    assert!(body["process"]["threadCount"].as_u64().is_some());
    assert_eq!(body["process"]["is64Bit"], serde_json::json!(true));
    assert!(body["managed"]["liveHeapBytes"].as_u64().is_some());
    assert!(body["managed"]["totalAllocatedBytes"].as_u64().is_some());
    assert!(body["tracked"]["directlyTrackedBytes"].as_u64().is_some());
    assert!(body["tracked"]["chartPdfs"]["count"].as_u64().is_some());
    assert!(body["tracked"]["flightTracker"]["logbookCacheLoaded"].is_boolean());

    // The original accepts only the reading and the heading, so the access
    // policy of the original refuses the request of another method.
    let response = http_post(
        server.local_addr,
        "/efbx/diagnostics/memory",
        &[("X-EFBX-Access", &token)],
        b"",
    );
    assert_eq!(response.status, 403);
    assert_eq!(
        response.header("x-efbx-access-error"),
        Some("page_not_allowed")
    );

    server.shutdown();
}

/// The address of the machine that is not the loopback.
///
/// The test that reads the page of the subscription needs a request that does
/// not come from the local machine, so it looks for the address of an
/// interface of the machine. The address of the documentation of the internet
/// protocol never answers, and the connection of the datagram sends no
/// packet.
fn external_address() -> Option<std::net::Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let address = socket.local_addr().ok()?.ip();
    match address {
        std::net::IpAddr::V4(ipv4) if !ipv4.is_loopback() && !ipv4.is_unspecified() => Some(ipv4),
        _ => None,
    }
}

#[test]
fn serves_the_page_of_the_subscription_to_a_device_without_a_subscription() {
    let Some(external) = external_address() else {
        // The machine has no address that is not the loopback, so the request
        // of another device cannot be made.
        return;
    };
    let frontend = TestFrontend::create();
    let mut server = spawn_server(ServerConfig {
        bind_addr: "0.0.0.0:0".parse().expect("valid test address"),
        app_name: "OpenEFB Test",
        app_version: "test-version",
        frontend_root: Some(frontend.root.clone()),
    })
    .expect("start test server");
    let address = SocketAddr::new(std::net::IpAddr::V4(external), server.local_addr.port());

    // The original answers the request of a device that is not the local
    // machine with the page of the subscription, before it checks the access
    // of the API, so the request carries no token.
    let response = http_get(address, "/");
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("x-efbx-premium-required"),
        Some("premium_apps")
    );
    assert_eq!(
        response.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert!(String::from_utf8_lossy(&response.body).contains("Premium Subscription Required"));

    // The original keeps the origin of every answer, because the page of the
    // subscription is served before the access of the API is checked.
    assert_eq!(response.header("access-control-allow-origin"), Some("*"));

    // The local machine reads the normal answer of the frontend.
    let local_address = SocketAddr::new(
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        server.local_addr.port(),
    );
    let local = http_get(local_address, "/");
    assert_eq!(local.status, 200);
    assert_eq!(local.header("x-efbx-premium-required"), None);

    server.shutdown();
}
