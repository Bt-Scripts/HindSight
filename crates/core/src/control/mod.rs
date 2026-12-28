mod auth;
mod connection;
mod file;
mod handshake;
mod protocol;
mod server;

use std::io;
use std::path::PathBuf;

pub use file::{
    ConnectionInfo, read_connection_file, remove_connection_file, write_connection_file,
};
pub use protocol::{ClientMessage, ErrorCode, ParseError, ServerMessage, parse_client_message};
pub use server::{ServerHandle, start};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_MESSAGE_BYTES: usize = 4096;
pub const MIN_CLIP_SECONDS: u32 = 1;
pub const MAX_CLIP_SECONDS: u32 = 3600;
pub const MAX_CONNECTIONS: usize = 8;
pub const CLOSE_CODE_UNAUTHORIZED: u16 = 4001;

pub trait ControlHandler: Send + Sync + 'static {
    fn status(&self) -> StatusInfo;
    fn save_clip(&self, seconds: u32) -> Result<SaveOutcome, SaveFailure>;

    fn upload_latest(&self) -> Result<UploadOutcome, SaveFailure> {
        Err(SaveFailure {
            code: ErrorCode::NotConfigured,
            message: "Uploading clips is not set up in this app.".to_string(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusInfo {
    pub recording: bool,
    pub paused: bool,
    pub buffer_seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveOutcome {
    pub path: PathBuf,
    pub seconds: u32,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadOutcome {
    pub path: PathBuf,
    pub url: String,
    pub reused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFailure {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub port: u16,
    pub port_attempts: u16,
    pub token: String,
    pub app_version: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error("could not bind any port in {first}..={last}: {source}")]
    Bind {
        first: u16,
        last: u16,
        source: io::Error,
    },
    #[error("server setup failed: {0}")]
    Setup(#[from] io::Error),
    #[error("auth token must not be empty")]
    EmptyToken,
}
