//! End-to-end check for a generated application archive: pack the sample app,
//! serve it through the connector, and verify the archived assets and headers.

use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use openefb_appbin::pack_dir;
use openefb_server::{spawn_server, AppCatalogueEntry, ServerConfig};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

const APP_FOLDER: &str = "openefb-hello";
const LOCAL_APP_FOLDER: &str = "local-app";
const LOCAL_APP_ID: &str = "LOCAL_APP";

static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct TestArchive {
    base: PathBuf,
    root: PathBuf,
    sample: PathBuf,
}

impl TestArchive {
    fn create() -> Self {
        let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before the Unix epoch")
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "openefb-appbin-e2e-{}-{sequence}-{nanos}",
            std::process::id()
        ));
        let root = base.join("efbFiles");
        let app_dir = root.join(APP_FOLDER);
        fs::create_dir_all(&app_dir).expect("create the application directory");

        let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/hello-efbx")
            .canonicalize()
            .expect("locate the sample application");
        let key = [0x42_u8; 32];
        let archive = pack_dir(&sample, &key).expect("pack the sample application");
        fs::write(app_dir.join("app.bin"), archive).expect("write app.bin");
        fs::write(root.join("index.html"), "<html>shell</html>").expect("write shell HTML");

        let local_source = base.join("local-source");
        fs::create_dir_all(local_source.join("json")).expect("create local config directory");
        fs::create_dir_all(local_source.join("img")).expect("create local image directory");
        fs::write(
            local_source.join("index.html"),
            "<html><body>Local application</body></html>",
        )
        .expect("write local index.html");
        fs::write(
            local_source.join("main.html"),
            "<html><body>Local application main</body></html>",
        )
        .expect("write local main.html");
        fs::write(
            local_source.join("json").join("config.json"),
            serde_json::json!({
                "appfolder": LOCAL_APP_FOLDER,
                "appID": LOCAL_APP_ID,
                "appName": "Local App",
                "appImg": "img/local.svg",
                "initSrc": "main.html",
                "local": true
            })
            .to_string(),
        )
        .expect("write local config");
        fs::write(local_source.join("img").join("local.svg"), "<svg/>").expect("write local icon");
        let local_archive = pack_dir(&local_source, &key).expect("pack the local application");
        let local_app_dir = root.join(LOCAL_APP_FOLDER);
        fs::create_dir_all(&local_app_dir).expect("create the local application directory");
        fs::write(local_app_dir.join("app.bin"), local_archive).expect("write local app.bin");

        Self { base, root, sample }
    }

    fn start(&self) -> openefb_server::ServerHandle {
        let server = spawn_server(ServerConfig {
            bind_addr: "127.0.0.1:0".parse().expect("valid test address"),
            app_name: "OpenEFB App Bin Test",
            app_version: "test-version",
            frontend_root: Some(self.root.clone()),
            remote_frontend_origin: None,
        })
        .expect("start the test server");
        server
            .set_archive_key_base64(&BASE64.encode([0x42_u8; 32]))
            .expect("configure the archive key");
        server.bind_account("12345").expect("bind the test account");
        server.set_app_catalogue(&[AppCatalogueEntry::new("1", APP_FOLDER)]);
        server
    }
}

impl Drop for TestArchive {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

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

fn get(address: SocketAddr, path: &str) -> Response {
    get_with_headers(address, path, &[])
}

fn get_with_headers(address: SocketAddr, path: &str, headers: &[(&str, &str)]) -> Response {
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

fn bootstrap_token(response: &Response) -> String {
    let body = String::from_utf8_lossy(&response.body);
    let marker = "const token = \"";
    let start = body.find(marker).expect("bootstrap token marker") + marker.len();
    let end = body[start..].find('"').expect("bootstrap token terminator") + start;
    body[start..end].to_owned()
}

#[test]
fn serves_a_built_app_from_its_encrypted_archive() {
    let fixture = TestArchive::create();
    let mut server = fixture.start();

    let shell = get(server.local_addr, &format!("/{APP_FOLDER}/index.html"));
    assert_eq!(shell.status, 200, "the archived wrapper should be served");
    let body = String::from_utf8_lossy(&shell.body);
    assert!(
        body.contains("Hello EFBX"),
        "the wrapper is the packed file"
    );
    assert!(body.contains("<script data-efbx-api-bootstrap>"));
    assert_eq!(
        shell.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        shell.header("cache-control"),
        Some("no-store, no-cache, must-revalidate, max-age=0")
    );
    assert!(shell
        .header("set-cookie")
        .is_some_and(|cookie| cookie.starts_with("EFBX-Resources=resources.")));

    let main = get(server.local_addr, &format!("/{APP_FOLDER}/main.html"));
    assert_eq!(main.status, 200);
    let body = String::from_utf8_lossy(&main.body);
    assert!(body.contains("Hello EFBX"));
    assert!(body.contains("initialiseApp"));
    assert!(body.contains("data-efbx-api-bootstrap"));

    let style = get(server.local_addr, &format!("/{APP_FOLDER}/css/style.css"));
    assert_eq!(style.status, 200);
    assert_eq!(
        style.body,
        fs::read(fixture.sample.join("css/style.css")).expect("read the source stylesheet")
    );
    assert_eq!(style.header("content-type"), Some("text/css"));
    // The stylesheet of an archive only changes when the archive changes, so
    // the connector serves it with the headers of a cache and an etag.
    assert_eq!(style.header("cache-control"), Some("public, max-age=86400"));
    assert!(style.header("etag").is_some());

    let config = get(
        server.local_addr,
        &format!("/{APP_FOLDER}/json/config.json"),
    );
    assert_eq!(config.status, 200);
    let body = String::from_utf8_lossy(&config.body);
    assert!(body.contains("OPENEFB_HELLO"));
    assert!(body.contains(APP_FOLDER));

    let logo = get(server.local_addr, &format!("/{APP_FOLDER}/img/logo.png"));
    assert_eq!(logo.status, 200);
    assert_eq!(
        logo.body,
        fs::read(fixture.sample.join("img/logo.png")).expect("read the source logo")
    );
    assert_eq!(logo.header("content-type"), Some("image/png"));
    assert_eq!(logo.header("cache-control"), Some("public, max-age=86400"));

    server.shutdown();
}

#[test]
fn discovers_a_local_application_in_the_home_screen_catalogue() {
    let fixture = TestArchive::create();
    let mut server = fixture.start();

    let shell = get(server.local_addr, "/");
    assert_eq!(shell.status, 200);
    let token = bootstrap_token(&shell);

    // The identifier endpoint discovers local applications independently.
    let identifiers = get_with_headers(
        server.local_addr,
        "/efbx/settings/appids",
        &[("X-EFBX-Access", token.as_str())],
    );
    assert_eq!(identifiers.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&identifiers.body).expect("valid identifier JSON");
    assert!(body
        .as_array()
        .expect("an identifier array")
        .iter()
        .any(|identifier| identifier == LOCAL_APP_ID));

    let catalogue = get_with_headers(
        server.local_addr,
        "/efbx/settings/apps",
        &[("X-EFBX-Access", token.as_str())],
    );
    assert_eq!(catalogue.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&catalogue.body).expect("valid catalogue JSON");
    assert_eq!(
        body[LOCAL_APP_ID]["FolderName"],
        serde_json::json!(LOCAL_APP_FOLDER)
    );
    assert_eq!(
        body[LOCAL_APP_ID]["AppName"],
        serde_json::json!("Local App")
    );
    assert_eq!(
        body[LOCAL_APP_ID]["AppImg"],
        serde_json::json!("local-app/img/local.svg")
    );

    // Replacing the account catalogue must not remove the local application.
    server.set_app_catalogue(&[AppCatalogueEntry::new("42", "eBrief")]);
    let refreshed = get_with_headers(
        server.local_addr,
        "/efbx/settings/apps",
        &[("X-EFBX-Access", token.as_str())],
    );
    assert_eq!(refreshed.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&refreshed.body).expect("valid refreshed catalogue JSON");
    assert_eq!(body["42"]["FolderName"], serde_json::json!("eBrief"));
    assert_eq!(
        body[LOCAL_APP_ID]["FolderName"],
        serde_json::json!(LOCAL_APP_FOLDER)
    );

    let local_index = get(
        server.local_addr,
        &format!("/{LOCAL_APP_FOLDER}/index.html"),
    );
    assert_eq!(local_index.status, 200);
    assert!(String::from_utf8_lossy(&local_index.body).contains("Local application"));
    assert!(String::from_utf8_lossy(&local_index.body).contains("data-efbx-api-bootstrap"));

    let local_main = get(server.local_addr, &format!("/{LOCAL_APP_FOLDER}/main.html"));
    assert_eq!(local_main.status, 200);
    assert!(String::from_utf8_lossy(&local_main.body).contains("Local application main"));

    let icon = get(
        server.local_addr,
        &format!("/{LOCAL_APP_FOLDER}/img/local.svg"),
    );
    assert_eq!(icon.status, 200);
    assert_eq!(icon.body, b"<svg/>");
    assert_eq!(icon.header("content-type"), Some("image/svg+xml"));

    server.shutdown();
}

#[test]
fn discovers_and_serves_unencrypted_local_apps_without_an_archive_key() {
    let fixture = TestArchive::create();

    let plain_zip_folder = "plain-zip-app";
    let plain_zip_id = "PLAIN_ZIP_APP";
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    writer
        .start_file("index.html", options)
        .expect("start plain index.html");
    writer
        .write_all(b"<html><body>Plain ZIP app</body></html>")
        .expect("write plain index.html");
    writer
        .start_file("main.html", options)
        .expect("start plain main.html");
    writer
        .write_all(b"<html><body>Plain ZIP main</body></html>")
        .expect("write plain main.html");
    writer
        .start_file("json/config.json", options)
        .expect("start plain config.json");
    writer
        .write_all(
            serde_json::json!({
                "appfolder": plain_zip_folder,
                "appID": plain_zip_id,
                "appName": "Plain ZIP App",
                "initSrc": "main.html",
                "local": true
            })
            .to_string()
            .as_bytes(),
        )
        .expect("write plain config.json");
    let plain_zip_bytes = writer.finish().expect("finish plain ZIP").into_inner();
    let plain_zip_dir = fixture.root.join(plain_zip_folder);
    fs::create_dir_all(&plain_zip_dir).expect("create plain ZIP app dir");
    fs::write(plain_zip_dir.join("app.bin"), plain_zip_bytes).expect("write plain app.bin");

    let loose_folder = "loose-app";
    let loose_id = "LOOSE_APP";
    let loose_dir = fixture.root.join(loose_folder);
    fs::create_dir_all(loose_dir.join("json")).expect("create loose config dir");
    fs::create_dir_all(loose_dir.join("img")).expect("create loose image dir");
    fs::write(
        loose_dir.join("index.html"),
        "<html><body>Loose folder app</body></html>",
    )
    .expect("write loose index.html");
    fs::write(
        loose_dir.join("main.html"),
        "<html><body>Loose folder main</body></html>",
    )
    .expect("write loose main.html");
    fs::write(loose_dir.join("img").join("icon.svg"), "<svg/>").expect("write loose icon");
    fs::write(
        loose_dir.join("json").join("config.json"),
        serde_json::json!({
            "appfolder": loose_folder,
            "appID": loose_id,
            "appName": "Loose App",
            "appImg": "img/icon.svg",
            "initSrc": "main.html",
            "local": true
        })
        .to_string(),
    )
    .expect("write loose config.json");

    let mut server = spawn_server(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().expect("valid test address"),
        app_name: "OpenEFB Unencrypted App Test",
        app_version: "test-version",
        frontend_root: Some(fixture.root.clone()),
        remote_frontend_origin: None,
    })
    .expect("start the test server without an archive key");

    let shell = get(server.local_addr, "/");
    assert_eq!(shell.status, 200);
    let token = bootstrap_token(&shell);

    let identifiers = get_with_headers(
        server.local_addr,
        "/efbx/settings/appids",
        &[("X-EFBX-Access", token.as_str())],
    );
    assert_eq!(identifiers.status, 200);
    let ids: serde_json::Value =
        serde_json::from_slice(&identifiers.body).expect("valid identifier JSON");
    let id_array = ids.as_array().expect("an identifier array");
    assert!(id_array.iter().any(|id| id == plain_zip_id));
    assert!(id_array.iter().any(|id| id == loose_id));
    // Encrypted local app remains hidden without the session key.
    assert!(!id_array.iter().any(|id| id == LOCAL_APP_ID));

    let catalogue = get_with_headers(
        server.local_addr,
        "/efbx/settings/apps",
        &[("X-EFBX-Access", token.as_str())],
    );
    assert_eq!(catalogue.status, 200);
    let body: serde_json::Value =
        serde_json::from_slice(&catalogue.body).expect("valid catalogue JSON");
    assert_eq!(body[plain_zip_id]["FolderName"], plain_zip_folder);
    assert_eq!(body[loose_id]["FolderName"], loose_folder);
    assert_eq!(body[loose_id]["AppImg"], "loose-app/img/icon.svg");

    let plain_index = get(
        server.local_addr,
        &format!("/{plain_zip_folder}/index.html"),
    );
    assert_eq!(plain_index.status, 200);
    let plain_html = String::from_utf8_lossy(&plain_index.body);
    assert!(plain_html.contains("Plain ZIP app"));
    assert!(plain_html.contains("data-efbx-api-bootstrap"));

    let loose_folder_index = get(server.local_addr, &format!("/{loose_folder}"));
    assert_eq!(loose_folder_index.status, 200);
    let loose_html = String::from_utf8_lossy(&loose_folder_index.body);
    assert!(loose_html.contains("Loose folder app"));
    assert!(loose_html.contains("data-efbx-api-bootstrap"));
    assert_eq!(
        loose_folder_index.header("content-type"),
        Some("text/html; charset=utf-8")
    );

    let loose_main = get(server.local_addr, &format!("/{loose_folder}/main.html"));
    assert_eq!(loose_main.status, 200);
    assert!(String::from_utf8_lossy(&loose_main.body).contains("Loose folder main"));

    let loose_icon = get(server.local_addr, &format!("/{loose_folder}/img/icon.svg"));
    assert_eq!(loose_icon.status, 200);
    assert_eq!(loose_icon.body, b"<svg/>");
    assert_eq!(loose_icon.header("content-type"), Some("image/svg+xml"));

    // Configuring a session key later must still serve the plain ZIP app.
    server
        .set_archive_key_base64(&BASE64.encode([0x42_u8; 32]))
        .expect("configure the archive key");
    let plain_main = get(server.local_addr, &format!("/{plain_zip_folder}/main.html"));
    assert_eq!(plain_main.status, 200);
    assert!(String::from_utf8_lossy(&plain_main.body).contains("Plain ZIP main"));

    server.shutdown();
}
