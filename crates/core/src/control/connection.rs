use std::io;
use std::net::TcpStream;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tungstenite::{Bytes, Error as WsError, Message, WebSocket, accept_hdr_with_config};

use super::auth::tokens_match;
use super::handshake::HandshakeGuard;
use super::protocol::{
    ClientMessage, ErrorCode, ServerMessage, parse_client_message, validate_seconds,
};
use super::server::Shared;
use super::{CLOSE_CODE_UNAUTHORIZED, ControlHandler, MAX_MESSAGE_BYTES, SaveFailure};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const PING_INTERVAL: Duration = Duration::from_secs(30);
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const CLOSE_GRACE: Duration = Duration::from_secs(1);
const MAX_PENDING_JOBS: usize = 4;

enum Flow {
    Continue,
    Stop,
}

pub(super) fn run(stream: TcpStream, shared: &Arc<Shared>) {
    let delay = shared.failures.handshake_delay();
    if !delay.is_zero() {
        thread::sleep(delay);
    }
    let Ok(ws) = handshake(stream, shared) else {
        return;
    };
    Connection::new(ws, Arc::clone(shared)).serve();
}

fn handshake(stream: TcpStream, shared: &Shared) -> Result<WebSocket<TcpStream>, io::Error> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let ws = accept_hdr_with_config(stream, HandshakeGuard::new(shared.port), Some(config))
        .map_err(|err| io::Error::other(err.to_string()))?;
    ws.get_ref().set_read_timeout(Some(POLL_INTERVAL))?;
    Ok(ws)
}

struct Connection {
    ws: WebSocket<TcpStream>,
    shared: Arc<Shared>,
    outbox_tx: Sender<ServerMessage>,
    outbox_rx: Receiver<ServerMessage>,
    pending_jobs: Arc<AtomicUsize>,
    last_inbound: Instant,
    last_ping: Instant,
    closing_since: Option<Instant>,
    counted: bool,
}

impl Drop for Connection {
    fn drop(&mut self) {
        if self.counted {
            self.shared.authenticated.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Connection {
    fn new(ws: WebSocket<TcpStream>, shared: Arc<Shared>) -> Self {
        let (outbox_tx, outbox_rx) = mpsc::channel();
        let now = Instant::now();
        Self {
            ws,
            shared,
            outbox_tx,
            outbox_rx,
            pending_jobs: Arc::new(AtomicUsize::new(0)),
            last_inbound: now,
            last_ping: now,
            closing_since: None,
            counted: false,
        }
    }

    fn serve(&mut self) {
        loop {
            if self.shared.stop.load(Ordering::SeqCst) {
                self.begin_close(CloseCode::Away, "shutting down");
            }
            if !self.flush_outbox() || self.should_stop_waiting() || !self.keepalive() {
                break;
            }
            let flow = match self.ws.read() {
                Ok(message) => self.on_message(message),
                Err(err) => self.on_error(err),
            };
            if matches!(flow, Flow::Stop) {
                break;
            }
        }
        let _ = self.ws.flush();
    }

    fn should_stop_waiting(&self) -> bool {
        self.closing_since
            .is_some_and(|since| since.elapsed() > CLOSE_GRACE)
    }

    fn keepalive(&mut self) -> bool {
        if self.last_inbound.elapsed() > IDLE_TIMEOUT {
            return false;
        }
        if self.closing_since.is_none() && self.last_ping.elapsed() >= PING_INTERVAL {
            self.last_ping = Instant::now();
            return self.send_raw(Message::Ping(Bytes::new()));
        }
        true
    }

    fn on_message(&mut self, message: Message) -> Flow {
        self.last_inbound = Instant::now();
        match message {
            Message::Text(text) if self.closing_since.is_none() => {
                self.handle_text(text.as_str());
                Flow::Continue
            }
            Message::Binary(_) if self.closing_since.is_none() => {
                self.send(&ServerMessage::error(
                    None,
                    ErrorCode::BadRequest,
                    "binary frames are not supported",
                ));
                Flow::Continue
            }
            Message::Close(_) => {
                let _ = self.ws.flush();
                Flow::Stop
            }
            _ => Flow::Continue,
        }
    }

    fn on_error(&mut self, err: WsError) -> Flow {
        match err {
            WsError::Io(io_err) if is_timeout(&io_err) => Flow::Continue,
            WsError::Capacity(_) => {
                self.send(&ServerMessage::error(
                    None,
                    ErrorCode::BadRequest,
                    "message too large",
                ));
                self.begin_close(CloseCode::Size, "message too large");
                let _ = self.ws.flush();
                Flow::Stop
            }
            _ => Flow::Stop,
        }
    }

    fn begin_close(&mut self, code: CloseCode, reason: &str) {
        if self.closing_since.is_some() {
            return;
        }
        self.closing_since = Some(Instant::now());
        let frame = CloseFrame {
            code,
            reason: reason.into(),
        };
        let _ = self.ws.close(Some(frame));
    }

    fn flush_outbox(&mut self) -> bool {
        while let Ok(message) = self.outbox_rx.try_recv() {
            if self.closing_since.is_none() && !self.send(&message) {
                return false;
            }
        }
        true
    }

    fn send(&mut self, message: &ServerMessage) -> bool {
        self.send_raw(Message::text(message.to_json()))
    }

    fn send_raw(&mut self, message: Message) -> bool {
        match self.ws.send(message) {
            Ok(()) => true,
            Err(WsError::Io(io_err)) => is_timeout(&io_err),
            Err(_) => false,
        }
    }

    fn handle_text(&mut self, text: &str) {
        let message = match parse_client_message(text) {
            Ok(message) => message,
            Err(err) => {
                self.send(&ServerMessage::error(
                    err.id,
                    ErrorCode::BadRequest,
                    &err.message,
                ));
                return;
            }
        };
        if message.requires_token() {
            if !self.is_authorized(&message) {
                self.reject_unauthorized();
                return;
            }
            self.count_client();
        }
        self.dispatch(message);
    }

    fn count_client(&mut self) {
        if !self.counted {
            self.counted = true;
            self.shared.authenticated.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn is_authorized(&self, message: &ClientMessage) -> bool {
        let provided = message.token().unwrap_or("");
        tokens_match(&self.shared.config.token, provided) && !provided.is_empty()
    }

    fn reject_unauthorized(&mut self) {
        self.shared.failures.record_failure();
        self.send(&ServerMessage::error(
            None,
            ErrorCode::Unauthorized,
            "invalid or missing token",
        ));
        self.begin_close(CloseCode::Library(CLOSE_CODE_UNAUTHORIZED), "unauthorized");
    }

    fn dispatch(&mut self, message: ClientMessage) {
        match message {
            ClientMessage::Ping => {
                self.send(&ServerMessage::Pong);
            }
            ClientMessage::Hello { .. } => {
                let status = self.shared.handler.status();
                let reply =
                    ServerMessage::hello(&self.shared.config.app_version, status.buffer_seconds);
                self.send(&reply);
            }
            ClientMessage::Status { .. } => {
                let status = self.shared.handler.status();
                self.send(&ServerMessage::Status {
                    ok: true,
                    recording: status.recording,
                    paused: status.paused,
                    buffer_seconds: status.buffer_seconds,
                });
            }
            ClientMessage::SaveClip { id, seconds, .. } => self.start_save(id, seconds),
            ClientMessage::UploadLatest { id, .. } => self.start_upload(id),
        }
    }

    fn too_busy(&mut self, id: &str, what: &str) -> bool {
        if self.pending_jobs.load(Ordering::SeqCst) < MAX_PENDING_JOBS {
            return false;
        }
        let message = ServerMessage::error(
            Some(id.to_owned()),
            ErrorCode::Busy,
            &format!("too many {what} in progress"),
        );
        self.send(&message);
        true
    }

    fn start_upload(&mut self, id: String) {
        if self.too_busy(&id, "uploads") {
            return;
        }
        self.send(&ServerMessage::UploadStarted { id: id.clone() });
        self.spawn_worker(id, "control-upload", run_upload);
    }

    fn start_save(&mut self, id: String, seconds: u32) {
        if !validate_seconds(seconds) {
            let message = ServerMessage::error(
                Some(id),
                ErrorCode::BadRequest,
                "seconds must be between 1 and 3600",
            );
            self.send(&message);
            return;
        }
        if self.too_busy(&id, "saves") {
            return;
        }
        self.send(&ServerMessage::SaveStarted { id: id.clone() });
        self.spawn_worker(id, "control-save", move |handler, id| {
            run_save(handler, id, seconds)
        });
    }

    fn spawn_worker<F>(&mut self, id: String, name: &str, job: F)
    where
        F: FnOnce(&dyn ControlHandler, &str) -> ServerMessage + Send + 'static,
    {
        self.pending_jobs.fetch_add(1, Ordering::SeqCst);
        let handler = Arc::clone(&self.shared.handler);
        let outbox = self.outbox_tx.clone();
        let pending = Arc::clone(&self.pending_jobs);
        let worker_id = id.clone();
        let spawned = thread::Builder::new().name(name.into()).spawn(move || {
            let reply = job(handler.as_ref(), &worker_id);
            let _ = outbox.send(reply);
            pending.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            self.pending_jobs.fetch_sub(1, Ordering::SeqCst);
            let reply = ServerMessage::error(
                Some(id),
                ErrorCode::Internal,
                "could not start a worker thread",
            );
            self.send(&reply);
        }
    }
}

fn run_upload(handler: &dyn ControlHandler, id: &str) -> ServerMessage {
    let result = panic::catch_unwind(AssertUnwindSafe(|| handler.upload_latest()));
    match result {
        Ok(Ok(outcome)) => {
            ServerMessage::upload_success(id, &outcome.path, &outcome.url, outcome.reused)
        }
        Ok(Err(SaveFailure { code, message })) => ServerMessage::upload_failure(id, code, message),
        Err(_) => {
            ServerMessage::upload_failure(id, ErrorCode::Internal, "upload handler panicked".into())
        }
    }
}

fn run_save(handler: &dyn ControlHandler, id: &str, seconds: u32) -> ServerMessage {
    let result = panic::catch_unwind(AssertUnwindSafe(|| handler.save_clip(seconds)));
    match result {
        Ok(Ok(outcome)) => {
            ServerMessage::save_success(id, &outcome.path, outcome.seconds, outcome.truncated)
        }
        Ok(Err(SaveFailure { code, message })) => ServerMessage::save_failure(id, code, message),
        Err(_) => {
            ServerMessage::save_failure(id, ErrorCode::Internal, "save handler panicked".into())
        }
    }
}

fn is_timeout(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}
