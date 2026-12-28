use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hindsight_core::control::{
    ControlHandler, ErrorCode, SaveFailure, SaveOutcome, ServerConfig, ServerHandle, StatusInfo,
    UploadOutcome, read_connection_file, remove_connection_file, start, write_connection_file,
};
use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{Message, WebSocket};

const TOKEN: &str = "test-token-123";
const FAILING_SECONDS: u32 = 13;
const BLOCKER_BASE_PORT: u16 = 30000;
const READ_TIMEOUT: Duration = Duration::from_secs(5);

struct FakeHandler {
    save_delay: Duration,
}

impl ControlHandler for FakeHandler {
    fn status(&self) -> StatusInfo {
        StatusInfo {
            recording: true,
            paused: false,
            buffer_seconds: 120,
        }
    }

    fn save_clip(&self, seconds: u32) -> Result<SaveOutcome, SaveFailure> {
        std::thread::sleep(self.save_delay);
        if seconds == FAILING_SECONDS {
            return Err(SaveFailure {
                code: ErrorCode::DiskFull,
                message: "no space left".into(),
            });
        }
        Ok(SaveOutcome {
            path: PathBuf::from("C:\\Clips\\clip.mp4"),
            seconds: seconds.min(120),
            truncated: seconds > 120,
        })
    }

    fn upload_latest(&self) -> Result<UploadOutcome, SaveFailure> {
        std::thread::sleep(self.save_delay);
        Ok(UploadOutcome {
            path: PathBuf::from("C:\\Clips\\clip.mp4"),
            url: "https://cdn.example.test/u/abc.mp4".into(),
            reused: false,
        })
    }
}

struct SaveOnlyHandler;

impl ControlHandler for SaveOnlyHandler {
    fn status(&self) -> StatusInfo {
        StatusInfo {
            recording: true,
            paused: false,
            buffer_seconds: 120,
        }
    }

    fn save_clip(&self, _seconds: u32) -> Result<SaveOutcome, SaveFailure> {
        Err(SaveFailure {
            code: ErrorCode::Internal,
            message: "unused".into(),
        })
    }
}

type Client = WebSocket<TcpStream>;

fn start_server(save_delay: Duration) -> ServerHandle {
    start_on(0, 1, save_delay)
}

fn start_on(port: u16, attempts: u16, save_delay: Duration) -> ServerHandle {
    let config = ServerConfig {
        port,
        port_attempts: attempts,
        token: TOKEN.to_owned(),
        app_version: "9.9.9".to_owned(),
    };
    start(config, Arc::new(FakeHandler { save_delay })).expect("server starts")
}

fn connect_with(
    port: u16,
    headers: &[(&'static str, &'static str)],
) -> Result<Client, tungstenite::Error> {
    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    let mut request = format!("ws://127.0.0.1:{port}/").into_client_request()?;
    for (name, value) in headers {
        request
            .headers_mut()
            .insert(*name, HeaderValue::from_static(value));
    }
    let (client, _) = tungstenite::client(request, stream).map_err(|err| match err {
        tungstenite::HandshakeError::Failure(inner) => inner,
        tungstenite::HandshakeError::Interrupted(_) => tungstenite::Error::ConnectionClosed,
    })?;
    Ok(client)
}

fn connect(port: u16) -> Client {
    connect_with(port, &[]).expect("client connects")
}

fn send_json(client: &mut Client, value: Value) {
    client
        .send(Message::text(value.to_string()))
        .expect("send succeeds");
}

fn recv_json(client: &mut Client) -> Value {
    loop {
        match client.read().expect("read succeeds") {
            Message::Text(text) => return serde_json::from_str(text.as_str()).expect("json"),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected frame: {other:?}"),
        }
    }
}

#[test]
fn hello_returns_app_info() {
    let server = start_server(Duration::ZERO);
    let mut client = connect(server.port());
    send_json(
        &mut client,
        json!({"type":"hello","token":TOKEN,"client":"streamdeck","version":"0.1.0"}),
    );
    let reply = recv_json(&mut client);
    assert_eq!(
        reply,
        json!({"type":"hello","ok":true,"app":"Hindsight","version":"9.9.9","protocol":1,"buffer_seconds":120})
    );
    server.stop();
}

fn wait_for_count(server: &ServerHandle, expected: usize) -> bool {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if server.client_count() == expected {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn client_count_tracks_authenticated_connections() {
    let server = start_server(Duration::ZERO);
    let mut client = connect(server.port());
    assert_eq!(server.client_count(), 0);
    send_json(
        &mut client,
        json!({"type":"hello","token":TOKEN,"client":"streamdeck","version":"0.1.0"}),
    );
    let _ = recv_json(&mut client);
    assert!(wait_for_count(&server, 1));
    let mut intruder = connect(server.port());
    send_json(&mut intruder, json!({"type":"hello","token":"wrong","client":"x","version":"0"}));
    let _ = recv_json(&mut intruder);
    assert_eq!(server.client_count(), 1);
    let _ = client.close(None);
    let _ = client.flush();
    drop(client);
    assert!(wait_for_count(&server, 0));
    server.stop();
}

#[test]
fn save_clip_success_sends_started_then_result() {
    let server = start_server(Duration::ZERO);
    let mut client = connect(server.port());
    send_json(
        &mut client,
        json!({"type":"save_clip","id":"c1","seconds":30,"token":TOKEN}),
    );
    assert_eq!(
        recv_json(&mut client),
        json!({"type":"save_started","id":"c1"})
    );
    assert_eq!(
        recv_json(&mut client),
        json!({"type":"save_result","id":"c1","ok":true,"path":"C:\\Clips\\clip.mp4","seconds":30,"truncated":false})
    );
    server.stop();
}

#[test]
fn upload_latest_sends_started_then_the_link() {
    let server = start_server(Duration::ZERO);
    let mut client = connect(server.port());
    send_json(
        &mut client,
        json!({"type":"upload_latest","id":"u1","token":TOKEN}),
    );
    assert_eq!(
        recv_json(&mut client),
        json!({"type":"upload_started","id":"u1"})
    );
    assert_eq!(
        recv_json(&mut client),
        json!({"type":"upload_result","id":"u1","ok":true,"url":"https://cdn.example.test/u/abc.mp4","path":"C:\\Clips\\clip.mp4","reused":false})
    );
    server.stop();
}

#[test]
fn upload_latest_reports_not_configured_when_the_handler_cannot_upload() {
    let config = ServerConfig {
        port: 0,
        port_attempts: 1,
        token: TOKEN.to_owned(),
        app_version: "9.9.9".to_owned(),
    };
    let server = start(config, Arc::new(SaveOnlyHandler)).expect("server starts");
    let mut client = connect(server.port());
    send_json(
        &mut client,
        json!({"type":"upload_latest","id":"u2","token":TOKEN}),
    );
    assert_eq!(recv_json(&mut client)["type"], "upload_started");
    let reply = recv_json(&mut client);
    assert_eq!(reply["type"], "upload_result");
    assert_eq!(reply["id"], "u2");
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["error"], "not_configured");
    server.stop();
}

#[test]
fn upload_latest_needs_the_token() {
    let server = start_server(Duration::ZERO);
    let mut client = connect(server.port());
    send_json(
        &mut client,
        json!({"type":"upload_latest","id":"u3","token":"wrong"}),
    );
    let reply = recv_json(&mut client);
    assert_eq!(reply["type"], "error");
    assert_eq!(reply["error"], "unauthorized");
    server.stop();
}

#[test]
fn save_clip_failure_reports_error_code() {
    let server = start_server(Duration::ZERO);
    let mut client = connect(server.port());
    send_json(
        &mut client,
        json!({"type":"save_clip","id":"c2","seconds":FAILING_SECONDS,"token":TOKEN}),
    );
    assert_eq!(recv_json(&mut client)["type"], "save_started");
    assert_eq!(
        recv_json(&mut client),
        json!({"type":"save_result","id":"c2","ok":false,"error":"disk_full","message":"no space left"})
    );
    server.stop();
}

#[test]
fn ping_and_status_answer_while_save_is_running() {
    let server = start_server(Duration::from_millis(500));
    let mut client = connect(server.port());
    let started = Instant::now();
    send_json(
        &mut client,
        json!({"type":"save_clip","id":"slow","seconds":10,"token":TOKEN}),
    );
    assert_eq!(recv_json(&mut client)["type"], "save_started");
    send_json(&mut client, json!({"type":"ping"}));
    assert_eq!(recv_json(&mut client), json!({"type":"pong"}));
    send_json(&mut client, json!({"type":"status","token":TOKEN}));
    let status = recv_json(&mut client);
    assert_eq!(status["type"], "status");
    assert_eq!(status["recording"], true);
    assert!(started.elapsed() < Duration::from_millis(400));
    let result = recv_json(&mut client);
    assert_eq!(result["type"], "save_result");
    assert_eq!(result["id"], "slow");
    assert!(started.elapsed() >= Duration::from_millis(500));
    server.stop();
}

#[test]
fn invalid_seconds_get_bad_request_and_connection_stays_open() {
    let server = start_server(Duration::ZERO);
    let mut client = connect(server.port());
    for seconds in [0, 3601] {
        send_json(
            &mut client,
            json!({"type":"save_clip","id":"b","seconds":seconds,"token":TOKEN}),
        );
        let reply = recv_json(&mut client);
        assert_eq!(reply["type"], "error");
        assert_eq!(reply["error"], "bad_request");
        assert_eq!(reply["id"], "b");
    }
    send_json(&mut client, json!({"type":"mystery","token":TOKEN}));
    assert_eq!(recv_json(&mut client)["error"], "bad_request");
    send_json(&mut client, json!({"type":"ping"}));
    assert_eq!(recv_json(&mut client), json!({"type":"pong"}));
    server.stop();
}

#[test]
fn bad_token_gets_unauthorized_then_close_4001() {
    let server = start_server(Duration::ZERO);
    let mut client = connect(server.port());
    send_json(&mut client, json!({"type":"status","token":"wrong"}));
    let reply = recv_json(&mut client);
    assert_eq!(reply["type"], "error");
    assert_eq!(reply["error"], "unauthorized");
    loop {
        match client.read().expect("close frame arrives") {
            Message::Close(Some(frame)) => {
                assert_eq!(frame.code, CloseCode::Library(4001));
                break;
            }
            Message::Close(None) => panic!("close without code"),
            _ => continue,
        }
    }
    server.stop();
}

#[test]
fn missing_token_is_unauthorized() {
    let server = start_server(Duration::ZERO);
    let mut client = connect(server.port());
    send_json(&mut client, json!({"type":"hello"}));
    assert_eq!(recv_json(&mut client)["error"], "unauthorized");
    server.stop();
}

#[test]
fn origin_header_is_rejected_with_403() {
    let server = start_server(Duration::ZERO);
    let result = connect_with(server.port(), &[("Origin", "http://evil.example")]);
    match result {
        Err(tungstenite::Error::Http(response)) => assert_eq!(response.status().as_u16(), 403),
        other => panic!("expected 403, got {:?}", other.map(|_| ())),
    }
    server.stop();
}

#[test]
fn foreign_host_header_is_rejected() {
    let server = start_server(Duration::ZERO);
    let result = connect_with(server.port(), &[("Host", "evil.example:80")]);
    assert!(result.is_err());
    server.stop();
}

#[test]
fn oversized_message_is_rejected() {
    let server = start_server(Duration::ZERO);
    let mut client = connect(server.port());
    let padding = "a".repeat(8192);
    let _ = client.send(Message::text(
        json!({"type":"ping","pad":padding}).to_string(),
    ));
    let mut saw_pong = false;
    for _ in 0..4 {
        match client.read() {
            Ok(Message::Text(text)) => {
                saw_pong |= text.as_str().contains("pong");
            }
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => continue,
        }
    }
    assert!(!saw_pong);
    server.stop();
}

fn bind_blocker() -> (TcpListener, u16) {
    (BLOCKER_BASE_PORT..BLOCKER_BASE_PORT + 500)
        .find_map(|port| {
            TcpListener::bind((Ipv4Addr::LOCALHOST, port))
                .ok()
                .map(|listener| (listener, port))
        })
        .expect("a free port below the ephemeral range")
}

#[test]
fn falls_back_to_next_port_when_first_is_busy() {
    let (blocker, busy) = bind_blocker();
    let server = start_on(busy, 10, Duration::ZERO);
    assert_ne!(server.port(), busy);
    drop(blocker);
    assert!(server.port() > busy && server.port() <= busy + 9);
    let mut client = connect(server.port());
    send_json(&mut client, json!({"type":"ping"}));
    assert_eq!(recv_json(&mut client), json!({"type":"pong"}));
    server.stop();
}

#[test]
fn connection_file_round_trips_and_is_removed() {
    let dir = std::env::temp_dir().join(format!("hindsight-control-{}", std::process::id()));
    let path = dir.join("nested").join("connection.json");
    write_connection_file(&path, 47811, "tok").expect("write");
    let info = read_connection_file(&path).expect("read");
    assert_eq!(info.port, 47811);
    assert_eq!(info.token, "tok");
    assert_eq!(info.protocol, 1);
    assert_eq!(info.pid, std::process::id());
    write_connection_file(&path, 47812, "tok2").expect("overwrite");
    assert_eq!(read_connection_file(&path).expect("reread").port, 47812);
    remove_connection_file(&path);
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ninth_concurrent_connection_is_dropped() {
    let server = start_server(Duration::ZERO);
    let mut clients: Vec<Client> = (0..8).map(|_| connect(server.port())).collect();
    for client in &mut clients {
        send_json(client, json!({"type":"ping"}));
        assert_eq!(recv_json(client)["type"], "pong");
    }
    assert!(connect_with(server.port(), &[]).is_err());
    server.stop();
}
