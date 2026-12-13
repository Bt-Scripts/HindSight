use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::auth::FailureTracker;
use super::connection;
use super::{ControlError, ControlHandler, MAX_CONNECTIONS, ServerConfig};

const ACCEPT_POLL: Duration = Duration::from_millis(25);

pub(super) struct Shared {
    pub config: ServerConfig,
    pub port: u16,
    pub handler: Arc<dyn ControlHandler>,
    pub failures: FailureTracker,
    pub stop: AtomicBool,
    pub active: AtomicUsize,
    pub authenticated: AtomicUsize,
}

pub struct ServerHandle {
    port: u16,
    shared: Arc<Shared>,
    accept_thread: Option<JoinHandle<()>>,
}

impl ServerHandle {
    pub fn client_count(&self) -> usize {
        self.shared.authenticated.load(Ordering::SeqCst)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.accept_thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn start(
    config: ServerConfig,
    handler: Arc<dyn ControlHandler>,
) -> Result<ServerHandle, ControlError> {
    if config.token.is_empty() {
        return Err(ControlError::EmptyToken);
    }
    let listener = bind_with_fallback(config.port, config.port_attempts)?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let shared = Arc::new(Shared {
        config,
        port,
        handler,
        failures: FailureTracker::default(),
        stop: AtomicBool::new(false),
        active: AtomicUsize::new(0),
        authenticated: AtomicUsize::new(0),
    });
    let loop_shared = Arc::clone(&shared);
    let accept_thread = thread::Builder::new()
        .name("control-accept".into())
        .spawn(move || accept_loop(listener, loop_shared))?;
    Ok(ServerHandle {
        port,
        shared,
        accept_thread: Some(accept_thread),
    })
}

fn bind_with_fallback(first: u16, attempts: u16) -> Result<TcpListener, ControlError> {
    let attempts = attempts.max(1);
    let last = first.saturating_add(attempts - 1);
    let mut last_error = None;
    for port in first..=last {
        match TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))) {
            Ok(listener) => return Ok(listener),
            Err(err) => last_error = Some(err),
        }
    }
    let source = last_error.unwrap_or_else(|| std::io::Error::other("no ports attempted"));
    Err(ControlError::Bind {
        first,
        last,
        source,
    })
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    while !shared.stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                workers.retain(|worker| !worker.is_finished());
                if let Some(worker) = spawn_connection(stream, &shared) {
                    workers.push(worker);
                }
            }
            Err(_) => thread::sleep(ACCEPT_POLL),
        }
    }
    for worker in workers {
        let _ = worker.join();
    }
}

fn spawn_connection(stream: std::net::TcpStream, shared: &Arc<Shared>) -> Option<JoinHandle<()>> {
    if shared.active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
        shared.active.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    let conn_shared = Arc::clone(shared);
    let spawned = thread::Builder::new()
        .name("control-conn".into())
        .spawn(move || {
            connection::run(stream, &conn_shared);
            conn_shared.active.fetch_sub(1, Ordering::SeqCst);
        });
    match spawned {
        Ok(handle) => Some(handle),
        Err(_) => {
            shared.active.fetch_sub(1, Ordering::SeqCst);
            None
        }
    }
}
