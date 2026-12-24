//! Tests of the Connector's Discord sign-in routes and login page.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use axum::routing::post;
use axum::Router;
use openefb_server::{spawn_server, GuiCommand, ServerConfig};
use tokio::net::TcpListener;

struct Response {
    status: u16,
    body: String,
    headers: String,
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

fn http_request(
    address: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> Response {
    let mut stream = TcpStream::connect(address).expect("connect to the Connector");
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .expect("set read timeout");
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: {address}\r\n").expect("write request line");
    write!(stream, "Connection: close\r\n").expect("write request header");
    for (name, value) in headers {
        write!(stream, "{name}: {value}\r\n").expect("write request header");
    }
    write!(stream, "\r\n").expect("finish request headers");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read response");
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("HTTP response header boundary");
    let headers = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .expect("HTTP status");
    let body = String::from_utf8_lossy(&raw[split + 4..]).into_owned();
    Response {
        status,
        body,
        headers,
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "openefb-discord-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).expect("create test directory");
    path
}

#[test]
fn replaces_stale_efbx_login_forms_with_discord_sign_in() {
    let base = temp_dir("login-page");
    let root = base.join("efbFiles");
    std::fs::create_dir_all(&root).expect("create frontend root");
    std::fs::write(
        root.join("index_login.html"),
        "<form><input type='text' name='username'><input type='password' name='password'></form>",
    )
    .expect("write a stale efbX login form");

    let mut server = spawn_server(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        app_name: "OpenEFB Test",
        app_version: "test",
        frontend_root: Some(root.clone()),
    })
    .expect("start the Connector");

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build runtime");
    runtime.block_on(server.ensure_login_page(&root));

    let saved = std::fs::read_to_string(root.join("index_login.html")).expect("read login page");
    assert!(saved.contains("Sign in with Discord"));
    assert!(saved.contains("href=\"/oauth/discord/login\""));
    assert!(!saved.contains("type=\"password\""));
    assert!(!saved.contains("cloud/signin"));

    let response = http_request(server.local_addr, "GET", "/", &[]);
    assert_eq!(response.status, 200);
    assert!(response.body.contains("Sign in with Discord"));
    assert!(!response.body.contains("type=\"password\""));

    server.shutdown();
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn completes_discord_sign_in_and_saves_the_session() {
    let base = temp_dir("callback");
    let root = base.join("efbFiles");
    let app_data = base.join("app-data");
    std::fs::create_dir_all(&root).expect("create frontend root");
    std::fs::create_dir_all(&app_data).expect("create app data root");

    let requested = std::sync::Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let (address_tx, address_rx) = std::sync::mpsc::channel();
    let requested_for_mock = requested.clone();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build mock runtime");
        runtime.block_on(async move {
            let mock = Router::new().route(
                "/auth/discord/callback",
                post({
                    let requested = requested_for_mock;
                    move |axum::Json(body): axum::Json<serde_json::Value>| {
                        let requested = requested.clone();
                        async move {
                            requested.lock().unwrap().push(body);
                            axum::Json(serde_json::json!({
                                "userId": 42,
                                "access_token": "local-access-token",
                                "refresh_token": "local-refresh-token",
                            }))
                        }
                    }
                }),
            );
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind the mock cloud service");
            address_tx
                .send(listener.local_addr().expect("mock cloud address"))
                .expect("send the mock address");
            axum::serve(listener, mock).await.expect("serve mock cloud");
        });
    });
    let origin = format!(
        "http://{}",
        address_rx.recv().expect("receive mock address")
    );

    std::env::set_var("OPENEFB_CLOUD_ORIGIN", &origin);
    std::env::set_var("EFBX_API_ACCESS_MODE", "audit");

    let mut server = spawn_server(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        app_name: "OpenEFB Test",
        app_version: "test",
        frontend_root: Some(root.clone()),
    })
    .expect("start the Connector");
    server.set_app_data_root(Some(app_data.clone()));

    let login = http_request(server.local_addr, "GET", "/oauth/discord/login", &[]);
    assert_eq!(login.status, 302);
    assert_eq!(
        login.header("Location"),
        Some(format!("{origin}/auth/discord/login").as_str())
    );
    assert_eq!(login.header("Cache-Control"), Some("no-store"));

    let callback = http_request(
        server.local_addr,
        "GET",
        "/oauth/discord/callback?code=discord-code&state=csrf-state",
        &[("Referer", "https://discord.com/")],
    );
    assert_eq!(callback.status, 200);
    assert!(callback.body.contains("Signed in with Discord"));
    assert_eq!(server.gui_control().take(), Some(GuiCommand::Restart));
    let requests = requested.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["code"], "discord-code");
    assert_eq!(requests[0]["state"], "csrf-state");
    drop(requests);

    let settings: serde_json::Value = serde_json::from_slice(
        &std::fs::read(app_data.join("Settings.json")).expect("read the saved settings"),
    )
    .expect("valid settings JSON");
    assert_eq!(settings["root"]["accessCode"], "local-access-token");
    assert_eq!(settings["root"]["refreshToken"], "local-refresh-token");
    assert_eq!(settings["root"]["temp_refreshToken"], "");

    let denied = http_request(
        server.local_addr,
        "GET",
        "/oauth/discord/callback?error=access_denied",
        &[("Referer", "https://discord.com/")],
    );
    assert_eq!(denied.status, 400);
    assert!(denied.body.contains("Try again"));

    // The password endpoints are disabled with a pointer to Discord sign-in.
    for path in ["/efbx/cloud/signin", "/efbx/cloud/signup"] {
        let response = http_request(
            server.local_addr,
            "POST",
            path,
            &[("Content-Type", "application/json")],
        );
        assert_eq!(response.status, 410);
        assert!(response.body.contains("/oauth/discord/login"));
    }

    std::env::remove_var("OPENEFB_CLOUD_ORIGIN");
    std::env::remove_var("EFBX_API_ACCESS_MODE");
    server.shutdown();
    let _ = std::fs::remove_dir_all(base);
}
