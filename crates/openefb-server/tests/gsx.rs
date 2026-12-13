//! The tests of the orchestration of GSX.
//!
//! The original connector drives GSX through the Remote API v2 of Couatl,
//! which is a WebSocket server that runs with the simulator. The tests use a
//! fake server of GSX, because GSX does not run with the tests.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures_util::{SinkExt, StreamExt};
use openefb_server::{spawn_server, ServerConfig};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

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

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("a JSON body")
    }
}

fn http_request(
    address: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> HttpResponse {
    let mut stream = TcpStream::connect(address).expect("connect to OpenEFB server");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set read timeout");
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: {address}\r\n").expect("write request");
    write!(stream, "Connection: close\r\n").expect("write request headers");
    for (name, value) in headers {
        write!(stream, "{name}: {value}\r\n").expect("write request header");
    }
    write!(stream, "Content-Length: {}\r\n", body.len()).expect("write content length");
    write!(stream, "\r\n").expect("finish request headers");
    stream.write_all(body).expect("write request body");

    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .expect("read HTTP response");
    parse_response(response)
}

fn http_get(address: SocketAddr, path: &str, headers: &[(&str, &str)]) -> HttpResponse {
    http_request(address, "GET", path, headers, b"")
}

fn http_post(
    address: SocketAddr,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> HttpResponse {
    http_request(address, "POST", path, headers, body)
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

fn bootstrap_token(response: &HttpResponse) -> String {
    let body = String::from_utf8_lossy(&response.body);
    let marker = "const token = \"";
    let start = body.find(marker).expect("bootstrap token marker") + marker.len();
    let end = body[start..].find('"').expect("bootstrap token terminator") + start;
    body[start..end].to_owned()
}

/// The state of the fake server of GSX.
#[derive(Clone, Default)]
struct FakeGsx {
    /// The frames that the server received.
    received: Arc<Mutex<Vec<Value>>>,
    /// Whether the server answered a command.
    answered: Arc<AtomicBool>,
    /// The state of the service of the refuelling.
    refueling_state: Arc<Mutex<String>>,
}

impl FakeGsx {
    /// The frames that the server received.
    fn frames(&self) -> Vec<Value> {
        self.received
            .lock()
            .map(|frames| frames.clone())
            .unwrap_or_default()
    }

    /// The verbs of the commands that the server received.
    fn verbs(&self) -> Vec<String> {
        self.frames()
            .iter()
            .filter(|frame| frame.get("type").and_then(Value::as_str) == Some("command"))
            .filter_map(|frame| frame.get("verb").and_then(Value::as_str))
            .map(str::to_owned)
            .collect()
    }
}

/// Merges the document of a test into the state of GSX.
///
/// The document of the test wins over the state of the fake server.
fn merge(base: &mut Value, overlay: &Value) {
    match (base, overlay) {
        (Value::Object(base), Value::Object(overlay)) => {
            for (key, value) in overlay {
                match base.get_mut(key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        base.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (base, overlay) => {
            *base = overlay.clone();
        }
    }
}

/// Starts a fake server of GSX.
///
/// The server greets the client, publishes a state of GSX and answers every
/// command with a result, like the Remote API v2 of Couatl does.
fn start_fake_gsx(snapshot: Value) -> (SocketAddr, FakeGsx) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind the fake server of GSX");
    let address = listener
        .local_addr()
        .expect("the address of the fake server");
    let fake = FakeGsx {
        received: Arc::new(Mutex::new(Vec::new())),
        answered: Arc::new(AtomicBool::new(false)),
        refueling_state: Arc::new(Mutex::new("requested".to_owned())),
    };

    let received = Arc::clone(&fake.received);
    let answered = Arc::clone(&fake.answered);
    let refueling_state = Arc::clone(&fake.refueling_state);
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(_) => return,
        };
        runtime.block_on(async move {
            listener
                .set_nonblocking(true)
                .expect("set the fake server of GSX to non-blocking");
            let listener = match tokio::net::TcpListener::from_std(listener) {
                Ok(listener) => listener,
                Err(_) => return,
            };
            let (stream, _) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(_) => return,
            };
            let mut socket = match tokio_tungstenite::accept_async(stream).await {
                Ok(socket) => socket,
                Err(_) => return,
            };

            let hello = json!({
                "type": "hello",
                "gsxRunning": true,
                "capabilities": [ "gate", "handlerSet", "menu" ]
            });
            let mut state = json!({
                "type": "snapshot",
                "menuShown": false,
                "handlerData": {
                    "aircraft": { "icao": "EGLL" },
                    "airport": {
                        "icao": "EGLL",
                        "name": "London Heathrow",
                        "parkings": [
                            { "uiName": "A1", "index": 1, "type": "medium" }
                        ]
                    }
                },
                "settings": [ { "key": "refueling_time_acceleration", "value": 1.0 } ],
                "services": [
                    {
                        "id": "Refueling",
                        "state": refueling_state.lock().map(|state| state.clone()).unwrap_or_default(),
                        "statusText": "Waiting for the tanker",
                        "canTrigger": true
                    }
                ]
            });
            merge(&mut state, &snapshot);
            let _ = socket
                .send(Message::Text(hello.to_string().into()))
                .await;
            let _ = socket.send(Message::Text(state.to_string().into())).await;

            while let Some(message) = socket.next().await {
                let Ok(message) = message else {
                    break;
                };
                let Message::Text(text) = message else {
                    continue;
                };
                let Ok(frame) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                // The original records every frame of the session, also the
                // subscription of the client.
                if let Ok(mut frames) = received.lock() {
                    frames.push(frame.clone());
                }
                let is_command = frame.get("type").and_then(Value::as_str) == Some("command");
                if is_command {
                    let id = frame.get("id").and_then(Value::as_str).unwrap_or_default();
                    let verb = frame.get("verb").and_then(Value::as_str).unwrap_or_default();
                    // The original asks GSX for the state and then waits for
                    // the state that GSX pushes after the request, so the
                    // fake server pushes a fresh state for `state.get`.
                    if verb == "state.get" {
                        let fresh = state.clone();
                        if socket
                            .send(Message::Text(fresh.to_string().into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    let answer = json!({
                        "type": "result",
                        "id": id,
                        "ok": true,
                        "verb": verb,
                        "payload": { "accepted": true }
                    });
                    if socket
                        .send(Message::Text(answer.to_string().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    answered.store(true, Ordering::Release);
                }
            }
        });
    });

    (address, fake)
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
          }
        ]
      },
      "groundEquipment": {
        "route": "lvars",
        "departureActions": [
          { "lvar": "L:TEST_GPU", "value": 0 }
        ]
      },
      "aircraftFolderContains": [ "test" ]
    }
  ]
}"#;

/// A fake aircraft that records the writes of the flags of GSX.
#[derive(Default)]
struct FakeAircraft {
    written_variables: Mutex<Vec<(String, f64)>>,
}

impl openefb_server::AircraftOps for FakeAircraft {
    fn aircraft_title(&self) -> String {
        "Test Aircraft".to_owned()
    }

    fn connected(&self) -> bool {
        true
    }

    fn fuel_tanks(&self) -> Vec<openefb_server::aircraft_ops::FuelTankStatus> {
        Vec::new()
    }

    fn payload_stations(&self) -> Vec<openefb_server::PayloadStationInfo> {
        Vec::new()
    }

    fn empty_weight_kg(&self) -> f64 {
        0.0
    }

    fn payload_kg(&self) -> f64 {
        0.0
    }

    fn set_fuel_tank_level_kg<'a>(
        &'a self,
        _tank: &'a str,
        _level_kg: f64,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move { Ok(()) })
    }

    fn set_payload_station_weight_kg<'a>(
        &'a self,
        _index: i64,
        _weight_kg: f64,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move { Ok(()) })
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
        _name: &'a str,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<f64, String>> {
        Box::pin(async move { Ok(0.0) })
    }

    fn send_sim_event<'a>(
        &'a self,
        _event_id: u32,
        _name: &'a str,
        _data: u32,
        _group_id: u32,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move { Ok(()) })
    }

    fn call_comm_bus_event<'a>(
        &'a self,
        _event_name: &'a str,
        _broadcast: openefb_simconnect::transport::CommBusBroadcast,
        _data: &'a [u8],
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move { Ok(()) })
    }

    fn set_door_state<'a>(
        &'a self,
        _route: &'a str,
        _control: &'a openefb_server::aircraft_ops::DoorControl,
        _open: bool,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move { Ok(()) })
    }

    fn release_external_equipment<'a>(
        &'a self,
        _equipment: &'a str,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move { Ok(()) })
    }

    fn set_pmdg_gpu<'a>(
        &'a self,
        _connected: bool,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move { Ok(()) })
    }

    fn set_ifly_gpu<'a>(
        &'a self,
        _connected: bool,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move { Ok(()) })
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
            Ok(openefb_server::PmdgCduScreen {
                powered: true,
                lines: vec![String::new(); 14],
            })
        })
    }

    fn press_pmdg_cdu_key<'a>(
        &'a self,
        _route: &'a str,
        _event_number: u32,
        _delay_ms: u64,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move { Ok(()) })
    }

    fn read_pmdg_weight_unit<'a>(
        &'a self,
        _route: &'a str,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<Option<bool>, String>> {
        Box::pin(async move { Ok(None) })
    }

    fn native_airport_parkings<'a>(
        &'a self,
        _icao: &'a str,
    ) -> openefb_server::aircraft_ops::AircraftFuture<
        'a,
        Result<Vec<openefb_server::NativeParking>, String>,
    > {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn native_jetways<'a>(
        &'a self,
        _airport_icao: &'a str,
        _parking_indices: &'a [i32],
    ) -> openefb_server::aircraft_ops::AircraftFuture<
        'a,
        Result<Vec<openefb_server::NativeJetway>, String>,
    > {
        Box::pin(async move { Ok(Vec::new()) })
    }

    fn toggle_native_jetway<'a>(
        &'a self,
    ) -> openefb_server::aircraft_ops::AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move { Ok(()) })
    }
}

/// Starts a server that speaks with the fake server of GSX.
fn start_server(gsx: &SocketAddr) -> (openefb_server::ServerHandle, Arc<FakeAircraft>) {
    // The tests need the page of the shell, because it carries the token of
    // the account that signs the requests of the frontend.
    let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
    let base = std::env::temp_dir().join(format!(
        "openefb-gsx-test-{}-{sequence}",
        std::process::id()
    ));
    let root = base.join("efbFiles");
    std::fs::create_dir_all(&root).expect("create the test frontend root");
    std::fs::write(
        root.join("index.html"),
        "<html><head></head><body>shell</body></html>",
    )
    .expect("write index.html");

    let server = spawn_server(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().expect("valid test address"),
        app_name: "OpenEFB Test",
        app_version: "test-version",
        frontend_root: Some(root),
        origins: openefb_server::OriginConfig::default(),
    })
    .expect("start the OpenEFB server");
    server.bind_account("12345").expect("bind the test account");
    server.set_gsx_endpoint(Some(format!("ws://{gsx}")));
    server.set_gsx_prerequisites_satisfied(Some(true));

    // The original needs the session of the simulator, because it writes the
    // flags of the automation of GSX before it sends a command.
    server.set_aircraft_profiles(Some(Arc::new(
        openefb_server::AircraftProfileCatalogue::parse(TEST_AIRCRAFT_PROFILES)
            .expect("the test aircraft profiles"),
    )));
    let aircraft = Arc::new(FakeAircraft::default());
    server.set_aircraft_ops(Arc::clone(&aircraft) as Arc<dyn openefb_server::AircraftOps>);

    let mut state = openefb_server::SimState {
        connected: true,
        running: true,
        title: Some("Test Aircraft".to_owned()),
        aircraft_folder: Some("test-aircraft".to_owned()),
        ..openefb_server::SimState::default()
    };
    state.location.on_ground = true;
    state.location.engines_running = vec![false, false];
    state.updated_at = Some(SystemTime::now());
    server.publish_sim_state(state);

    (server, aircraft)
}

static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(0);

/// Waits for the session with the fake server of GSX.
///
/// The original starts the client of GSX in the background, so a command
/// that arrives before the session exists is refused with `not_connected`.
fn wait_for_gsx(server: &openefb_server::ServerHandle, token: &str) -> Value {
    for _ in 0..200 {
        let state = http_get(
            server.local_addr,
            "/efbx/gsx/v2/state",
            &[("X-EFBX-Access", token)],
        );
        let body = state.json();
        if body["Connected"] == json!(true) {
            return body;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("The session with the fake server of GSX did not open");
}

#[test]
fn answers_the_state_of_gsx_like_the_original() {
    let (address, fake) = start_fake_gsx(json!({}));
    let (mut server, _aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);

    // The original answers the state of GSX with the fields of the session.
    let body = wait_for_gsx(&server, &token);
    assert_eq!(body["Connected"], json!(true));
    assert_eq!(body["GsxRunning"], json!(true));

    // The original subscribes to the state, the prompts and the toasts when
    // the session opens.
    assert!(fake
        .frames()
        .iter()
        .any(|frame| frame["type"] == json!("subscribe")));

    server.shutdown();
}

#[test]
fn sends_a_command_to_gsx_like_the_original() {
    let (address, fake) = start_fake_gsx(json!({}));
    let (mut server, aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);
    wait_for_gsx(&server, &token);

    let response = http_post(
        server.local_addr,
        "/efbx/gsx/v2/command",
        &[("X-EFBX-Access", &token)],
        br#"{"verb": "state.get"}"#,
    );
    assert_eq!(response.status, 200);
    let body = response.json();
    assert_eq!(body["Success"], json!(true));

    // The original reads the state of GSX without touching the settings of
    // the session.
    let verbs = fake.verbs();
    assert_eq!(verbs, vec!["state.get".to_owned()], "{verbs:?}");

    // The original sends the other commands with the settings of the session
    // and with the handler of the aircraft.
    let response = http_post(
        server.local_addr,
        "/efbx/gsx/v2/command",
        &[("X-EFBX-Access", &token)],
        br#"{"verb": "menu.open"}"#,
    );
    assert_eq!(response.status, 200);

    let verbs = fake.verbs();
    assert!(verbs.contains(&"settings.set".to_owned()), "{verbs:?}");
    assert!(verbs.contains(&"handler.set".to_owned()), "{verbs:?}");
    assert!(verbs.contains(&"menu.open".to_owned()), "{verbs:?}");

    // The original disables the automation of GSX before and after it
    // reapplies the settings of the session.
    let written = aircraft
        .written_variables
        .lock()
        .map(|written| written.clone())
        .unwrap_or_default();
    let flags = written
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>();
    for flag in [
        "L:FSDT_GSX_AUTOMATION_DOORS",
        "L:FSDT_GSX_AUTOMATION_FUEL",
        "L:FSDT_GSX_AUTOMATION_PAYLOAD",
        "L:FSDT_GSX_AUTOMATION_GROUND_EQUIP",
        "L:FSDT_GSX_SET_LOADERS_STAY_UNTIL_DEPARTURE",
    ] {
        assert!(flags.contains(&flag), "{flags:?}");
    }
    assert!(written.iter().all(|(_, value)| *value == 0.0));

    server.shutdown();
}

#[test]
fn refuses_a_command_without_a_verb_like_the_original() {
    let (address, _fake) = start_fake_gsx(json!({}));
    let (mut server, _aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/gsx/v2/command",
        &[("X-EFBX-Access", &token)],
        br#"{}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], json!("missing_verb"));

    server.shutdown();
}

#[test]
fn picks_an_entry_of_the_menu_of_gsx_like_the_original() {
    let (address, fake) = start_fake_gsx(json!({}));
    let (mut server, _aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);
    wait_for_gsx(&server, &token);

    // The original refuses a choice without a number.
    let invalid = http_post(
        server.local_addr,
        "/efbx/gsx/v2/menu/pick",
        &[("X-EFBX-Access", &token)],
        br#"{"index": -1}"#,
    );
    assert_eq!(invalid.status, 400);
    assert_eq!(invalid.json()["error"], json!("invalid_index"));

    let response = http_post(
        server.local_addr,
        "/efbx/gsx/v2/menu/pick",
        &[("X-EFBX-Access", &token)],
        br#"{"index": 0}"#,
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.json()["Success"], json!(true));

    let picks = fake
        .frames()
        .iter()
        .filter(|frame| frame.get("verb").and_then(Value::as_str) == Some("menu.pick"))
        .count();
    assert_eq!(picks, 1);
    server.shutdown();
}

#[test]
fn answers_the_idle_state_of_the_fuel_job_like_the_original() {
    let (address, _fake) = start_fake_gsx(json!({}));
    let (mut server, _aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);

    let status = http_get(
        server.local_addr,
        "/efbx/gsx/fuel/status",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(status.status, 200);
    let body = status.json();
    assert_eq!(body["success"], json!(true));
    assert_eq!(body["active"], json!(false));
    assert_eq!(body["phase"], json!("idle"));
    assert_eq!(body["statusText"], json!(""));
    assert_eq!(body["menuEntries"], json!([]));

    server.shutdown();
}

#[test]
fn refuses_an_order_of_gsx_without_the_source_of_ebrief() {
    let (address, _fake) = start_fake_gsx(json!({}));
    let (mut server, _aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);

    let response = http_post(
        server.local_addr,
        "/efbx/gsx/fuel/order",
        &[("X-EFBX-Access", &token)],
        br#"{"requestSource": "other", "targetFuelKg": 1000}"#,
    );
    assert_eq!(response.status, 403);
    let body = response.json();
    assert_eq!(body["success"], json!(false));
    assert_eq!(body["error"], json!("ebrief_source_required"));
    assert_eq!(
        body["detail"],
        json!("Only eBrief can create an eBrief-owned GSX order.")
    );

    server.shutdown();
}

#[test]
fn answers_the_stands_of_gsx_like_the_original() {
    let (address, _fake) = start_fake_gsx(json!({
        "handlerData": {
            "airport": {
                "icao": "EGLL",
                "name": "London Heathrow",
                "parkings": [
                    { "uiName": "A1", "index": 1, "type": "medium" },
                    { "uiName": "B2", "index": 2, "type": "medium" }
                ]
            }
        }
    }));
    let (mut server, _aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);
    wait_for_gsx(&server, &token);

    // The original answers with the stands that GSX publishes.
    let response = http_get(
        server.local_addr,
        "/efbx/gsx/stands",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body = response.json();
    assert_eq!(body["available"], json!(true));
    assert_eq!(body["count"], json!(2));
    assert_eq!(body["stands"][0]["uiName"], json!("A1"));
    assert_eq!(body["stands"][0]["icaoClass"], json!("C/D"));

    server.shutdown();
}

#[test]
fn answers_that_gsx_has_no_airport_like_the_original() {
    let (address, _fake) = start_fake_gsx(json!({
        "handlerData": {
            "airport": { "parkings": null }
        }
    }));
    let (mut server, _aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);
    wait_for_gsx(&server, &token);

    // The original refuses the stands when GSX has not published the parking
    // places of the airport.
    let response = http_get(
        server.local_addr,
        "/efbx/gsx/stands",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 409);
    assert_eq!(response.json()["error"], json!("no_airport_context"));

    server.shutdown();
}

#[test]
fn answers_the_state_of_gsx_without_a_cache_like_the_original() {
    let (address, _fake) = start_fake_gsx(json!({}));
    let (mut server, _aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);

    let response = http_get(
        server.local_addr,
        "/efbx/gsx/v2/state",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("application/json"));

    server.shutdown();
}

/// The state of the service of the departure of GSX.
fn departure_service() -> Value {
    json!({
        "id": "Departure",
        "state": "available",
        "stateRaw": 1,
        "canTrigger": true,
        "detail": { "phase": "" }
    })
}

#[test]
fn publishes_the_progress_of_the_departure_like_the_original() {
    let (address, _fake) = start_fake_gsx(json!({
        "services": [ departure_service() ]
    }));
    let (mut server, _aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);
    wait_for_gsx(&server, &token);

    // The original publishes the progress of the departure with the state of
    // GSX, because the frontend of efbX reads both.
    let response = http_get(
        server.local_addr,
        "/efbx/gsx/v2/state",
        &[("X-EFBX-Access", &token)],
    );
    assert_eq!(response.status, 200);
    let body = response.json();
    let progress = &body["departureProgress"];
    assert_eq!(progress["state"], json!("INACTIVE"));
    assert_eq!(progress["directionSelected"], json!(null));
    assert_eq!(progress["confirmed"], json!(false));
    assert_eq!(progress["evidence"], json!("gsx-departure-service"));

    server.shutdown();
}

#[test]
fn asks_gsx_to_push_the_aircraft_back_like_the_original() {
    let (address, fake) = start_fake_gsx(json!({
        "services": [ departure_service() ]
    }));
    let (mut server, aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);
    wait_for_gsx(&server, &token);

    let response = http_post(
        server.local_addr,
        "/efbx/gsx/v2/command",
        &[("X-EFBX-Access", &token)],
        br#"{"verb": "service.trigger", "args": { "service": "Departure" }}"#,
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.json()["Success"], json!(true));

    // The original removes the ground equipment of the aircraft before it
    // asks GSX to push it back.
    let written = aircraft
        .written_variables
        .lock()
        .map(|written| written.clone())
        .unwrap_or_default();
    assert!(
        written
            .iter()
            .any(|(name, value)| name == "L:TEST_GPU" && *value == 0.0),
        "{written:?}"
    );

    // The original asks GSX for a fresh state before it sends the command.
    let verbs = fake.verbs();
    assert!(verbs.contains(&"state.get".to_owned()), "{verbs:?}");
    assert!(
        verbs.iter().any(|verb| verb == "service.trigger"),
        "{verbs:?}"
    );

    // The original notes that GSX accepted the departure.
    let state = http_get(
        server.local_addr,
        "/efbx/gsx/v2/state",
        &[("X-EFBX-Access", &token)],
    );
    let body = state.json();
    assert_eq!(body["departureProgress"]["state"], json!("REQUESTED"));
    assert_eq!(
        body["departureProgress"]["evidence"],
        json!("efbx-departure-command-accepted")
    );

    server.shutdown();
}

#[test]
fn refuses_the_departure_when_gsx_cannot_push_the_aircraft_back_like_the_original() {
    let (address, _fake) = start_fake_gsx(json!({
        "services": [
            { "id": "Departure", "state": "available", "stateRaw": 1, "canTrigger": false }
        ]
    }));
    let (mut server, _aircraft) = start_server(&address);

    let index = http_get(server.local_addr, "/", &[]);
    let token = bootstrap_token(&index);
    wait_for_gsx(&server, &token);

    let response = http_post(
        server.local_addr,
        "/efbx/gsx/v2/command",
        &[("X-EFBX-Access", &token)],
        br#"{"verb": "service.trigger", "args": { "service": "Departure" }}"#,
    );
    assert_eq!(response.status, 409);
    let body = response.json();
    assert_eq!(body["success"], json!(false));
    assert_eq!(
        body["error"],
        json!("GSX is no longer ready for departure. Please wait until it is available again.")
    );
    assert_eq!(body["detail"], body["error"]);

    server.shutdown();
}
