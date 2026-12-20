//! The cache of the assets of the frontend.
//!
//! The original answers every script and stylesheet with `no-store`, so the
//! client app reads them again on every start. The connector serves the
//! assets of its own frontend with the headers of a cache and an etag, and a
//! changed archive or file replaces the cache.

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use openefb_appbin::pack_dir;
use openefb_server::{spawn_server, ServerConfig};

const APP_FOLDER: &str = "openefb-hello";
const ARCHIVED_STYLESHEET: &str = "css/style.css";

static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// The key of the archives of the fixture.
const ARCHIVE_KEY: [u8; 32] = [0x31_u8; 32];

/// The frontend that holds one packed application and the shell.
struct Fixture {
    base: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn create() -> Self {
        let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before the Unix epoch")
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "openefb-asset-cache-e2e-{}-{sequence}-{nanos}",
            std::process::id()
        ));
        let root = base.join("efbFiles");
        let app_dir = root.join(APP_FOLDER);
        fs::create_dir_all(&app_dir).expect("create the application directory");

        let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/hello-efbx")
            .canonicalize()
            .expect("locate the sample application");
        let archive = pack_dir(&sample, &ARCHIVE_KEY).expect("pack the sample application");
        fs::write(app_dir.join("app.bin"), archive).expect("write app.bin");
        fs::write(root.join("index.html"), "<html>shell</html>").expect("write shell HTML");
        fs::create_dir_all(root.join("js")).expect("create the folder of the scripts");
        fs::write(root.join("js").join("shell.js"), "// shell").expect("write the script");

        Self { base, root }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// The answer of a request of the frontend.
struct Response {
    status: u16,
    headers: String,
    body: Vec<u8>,
}

impl Response {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.lines().skip(1).find_map(|line| {
            let (header_name, value) = line.split_once(':')?;
            header_name
                .eq_ignore_ascii_case(name)
                .then_some(value.trim())
        })
    }
}

fn get(address: SocketAddr, path: &str, headers: &[(&str, &str)]) -> Response {
    let mut stream = TcpStream::connect(address).expect("connect to the test server");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set the read timeout");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n"
    )
    .expect("write the request");
    for (name, value) in headers {
        write!(stream, "{name}: {value}\r\n").expect("write the request header");
    }
    write!(stream, "\r\n").expect("finish the request headers");

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read the response");
    let separator = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("HTTP response headers");
    let headers = String::from_utf8_lossy(&raw[..separator]).into_owned();
    let status = headers
        .lines()
        .next()
        .expect("status line")
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse::<u16>()
        .expect("numeric status code");
    Response {
        status,
        headers,
        body: raw[separator + 4..].to_vec(),
    }
}

fn start(fixture: &Fixture) -> openefb_server::ServerHandle {
    let server = spawn_server(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().expect("valid test address"),
        app_name: "OpenEFB Asset Cache Test",
        app_version: "test-version",
        frontend_root: Some(fixture.root.clone()),
        remote_frontend_origin: None,
    })
    .expect("start the test server");
    server
        .set_archive_key_base64(&BASE64.encode(ARCHIVE_KEY))
        .expect("configure the archive key");
    server
}

#[test]
fn keeps_the_assets_of_the_frontend_in_the_cache_of_the_client() {
    let fixture = Fixture::create();
    let mut server = start(&fixture);

    // The stylesheet of an archive is served with the headers of a cache and
    // an etag that names the content of the archive.
    let first = get(
        server.local_addr,
        &format!("/{APP_FOLDER}/{ARCHIVED_STYLESHEET}"),
        &[],
    );
    assert_eq!(first.status, 200);
    let etag = first
        .header("etag")
        .expect("the etag of the asset")
        .to_owned();
    assert!(!etag.is_empty());
    assert_eq!(first.header("cache-control"), Some("public, max-age=86400"));
    assert_eq!(
        first.header("x-efbx-cache-mode"),
        Some("dynamic-asset-cached-24h")
    );

    // The client app that sends the etag back reads that it already holds the
    // asset.
    let second = get(
        server.local_addr,
        &format!("/{APP_FOLDER}/{ARCHIVED_STYLESHEET}"),
        &[("If-None-Match", etag.as_str())],
    );
    assert_eq!(second.status, 304);
    assert!(second.body.is_empty());
    assert_eq!(second.header("etag"), Some(etag.as_str()));

    // A different etag does not match, so the asset is served again.
    let other = get(
        server.local_addr,
        &format!("/{APP_FOLDER}/{ARCHIVED_STYLESHEET}"),
        &[("If-None-Match", "\"other\"")],
    );
    assert_eq!(other.status, 200);

    // The stylesheet of the shell is served with the same headers.
    let shell = get(server.local_addr, "/js/shell.js", &[]);
    assert_eq!(shell.status, 200);
    let shell_etag = shell
        .header("etag")
        .expect("the etag of the file")
        .to_owned();
    assert_eq!(shell.header("cache-control"), Some("public, max-age=86400"));

    // A changed file replaces the cache of the client app.
    fs::write(fixture.root.join("js").join("shell.js"), "// changed").expect("write the script");
    let changed = get(
        server.local_addr,
        "/js/shell.js",
        &[("If-None-Match", shell_etag.as_str())],
    );
    assert_eq!(changed.status, 200);
    assert_eq!(changed.body, b"// changed");

    // The documents of HTML carry the token of the shell of the request, so
    // they never answer from the cache.
    let shell_page = get(server.local_addr, "/", &[]);
    assert_eq!(
        shell_page.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(shell_page.header("etag"), None);

    server.shutdown();

    // The headers of the original are served when the caching is off.
    std::env::set_var("OPENEFB_CACHE_ASSETS", "0");
    let fixture = Fixture::create();
    let mut server = start(&fixture);

    let script = get(server.local_addr, "/js/shell.js", &[]);
    assert_eq!(script.status, 200);
    assert_eq!(
        script.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert_eq!(
        script.header("x-efbx-cache-mode"),
        Some("dynamic-asset-no-cache")
    );
    assert_eq!(script.header("etag"), None);

    // The client app cannot revalidate an asset without an etag.
    let revalidated = get(
        server.local_addr,
        &format!("/{APP_FOLDER}/{ARCHIVED_STYLESHEET}"),
        &[("If-None-Match", etag.as_str())],
    );
    assert_eq!(revalidated.status, 200);

    server.shutdown();
    std::env::remove_var("OPENEFB_CACHE_ASSETS");
}
