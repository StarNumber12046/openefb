//! The key of the encrypted application archives comes from the environment.
//!
//! The original reads the key from the answer of the validation of the
//! session. The port may also read it from the environment, so that the client
//! app reads the archives that are already installed before the account is
//! signed in.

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

static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// The key of the archives of the fixture.
const ARCHIVE_KEY: [u8; 32] = [0x24_u8; 32];

/// The frontend that holds one packed application.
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
            "openefb-archive-key-e2e-{}-{sequence}-{nanos}",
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

        Self { base, root }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// Writes a request and reads the status of the answer.
fn get(address: SocketAddr, path: &str) -> u16 {
    let mut stream = TcpStream::connect(address).expect("connect to the test server");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set the read timeout");
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )
    .expect("write the request");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read the response");
    let text = String::from_utf8_lossy(&raw);
    text.split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

#[test]
fn reads_the_key_of_the_archives_from_the_environment() {
    let fixture = Fixture::create();

    // Without a key, the archive of the application cannot be read.
    std::env::remove_var("EFBX_AES_KEY");
    let mut server = spawn_server(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().expect("valid test address"),
        app_name: "OpenEFB Archive Key Test",
        app_version: "test-version",
        frontend_root: Some(fixture.root.clone()),
        remote_frontend_origin: None,
    })
    .expect("start the test server");
    assert_eq!(
        get(server.local_addr, &format!("/{APP_FOLDER}/index.html")),
        404,
        "the archive is not readable without a key"
    );
    server.shutdown();

    // The environment names the key of the archives, so the server reads them.
    std::env::set_var("EFBX_AES_KEY", BASE64.encode(ARCHIVE_KEY));
    let mut server = spawn_server(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().expect("valid test address"),
        app_name: "OpenEFB Archive Key Test",
        app_version: "test-version",
        frontend_root: Some(fixture.root.clone()),
        remote_frontend_origin: None,
    })
    .expect("start the test server");
    assert_eq!(
        get(server.local_addr, &format!("/{APP_FOLDER}/index.html")),
        200,
        "the archive is readable with the key of the environment"
    );
    server.shutdown();
    std::env::remove_var("EFBX_AES_KEY");
}
