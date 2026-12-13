use std::io;
use std::path::PathBuf;

use windows::Win32::Foundation::{ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL};

use crate::buffer::error::BufferError;
use crate::capture::CaptureError;
use crate::control::{ErrorCode, SaveFailure};
use crate::encode::EncodeError;
use crate::gpu::GpuError;
use crate::mp4::Mp4Error;

#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    #[error("invalid recorder configuration: {0}")]
    InvalidConfig(String),
    #[error("buffer directory {}: {source}", path.display())]
    BufferDir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Gpu(#[from] GpuError),
    #[error(transparent)]
    Capture(#[from] CaptureError),
    #[error(transparent)]
    Encode(#[from] EncodeError),
    #[error("failed to spawn the {name} thread: {source}")]
    Spawn {
        name: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("the recorder is not running")]
    Stopped,
    #[error("a recorder thread ended unexpectedly")]
    ThreadLost,
    #[error("video pipeline could not restart: {0}")]
    Restart(String),
}

impl RecorderError {
    pub fn is_device_lost(&self) -> bool {
        match self {
            RecorderError::Gpu(err) => err.is_device_lost(),
            RecorderError::Capture(err) => err.is_device_lost(),
            RecorderError::Encode(err) => err.is_device_lost(),
            _ => false,
        }
    }

    pub(crate) fn spawn(name: &'static str) -> impl FnOnce(io::Error) -> RecorderError {
        move |source| RecorderError::Spawn { name, source }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveErrorKind {
    NotRecording,
    Busy,
    DiskFull,
    Internal,
}

impl SaveErrorKind {
    pub fn code(self) -> ErrorCode {
        match self {
            SaveErrorKind::NotRecording => ErrorCode::NotRecording,
            SaveErrorKind::Busy => ErrorCode::Busy,
            SaveErrorKind::DiskFull => ErrorCode::DiskFull,
            SaveErrorKind::Internal => ErrorCode::Internal,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SaveError {
    pub kind: SaveErrorKind,
    pub message: String,
}

impl SaveError {
    pub fn new(kind: SaveErrorKind, message: impl Into<String>) -> SaveError {
        SaveError {
            kind,
            message: message.into(),
        }
    }

    pub fn code(&self) -> ErrorCode {
        self.kind.code()
    }

    pub(crate) fn from_io(context: &str, err: &io::Error) -> SaveError {
        let kind = if is_disk_full(err) {
            SaveErrorKind::DiskFull
        } else {
            SaveErrorKind::Internal
        };
        SaveError::new(kind, format!("{context}: {err}"))
    }

    pub(crate) fn from_mp4(err: &Mp4Error) -> SaveError {
        let disk_full = match err {
            Mp4Error::Io { source, .. } => is_disk_full(source),
            Mp4Error::Buffer(BufferError::Io { source, .. }) => is_disk_full(source),
            _ => false,
        };
        let kind = if disk_full {
            SaveErrorKind::DiskFull
        } else {
            SaveErrorKind::Internal
        };
        SaveError::new(kind, format!("writing the clip failed: {err}"))
    }
}

impl From<SaveError> for SaveFailure {
    fn from(err: SaveError) -> SaveFailure {
        SaveFailure {
            code: err.code(),
            message: err.message,
        }
    }
}

pub fn is_disk_full(err: &io::Error) -> bool {
    let full = [ERROR_DISK_FULL.0, ERROR_HANDLE_DISK_FULL.0];
    err.raw_os_error()
        .and_then(|code| u32::try_from(code).ok())
        .is_some_and(|code| full.contains(&code))
        || err.kind() == io::ErrorKind::StorageFull
}

pub(crate) fn buffer_error_is_disk_full(err: &BufferError) -> bool {
    matches!(err, BufferError::Io { source, .. } if is_disk_full(source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_full_codes_are_detected() {
        for code in [ERROR_DISK_FULL.0, ERROR_HANDLE_DISK_FULL.0] {
            assert!(is_disk_full(&io::Error::from_raw_os_error(code as i32)));
        }
        assert!(!is_disk_full(&io::Error::from_raw_os_error(5)));
    }

    #[test]
    fn save_errors_map_to_protocol_codes() {
        let cases = [
            (SaveErrorKind::NotRecording, ErrorCode::NotRecording),
            (SaveErrorKind::Busy, ErrorCode::Busy),
            (SaveErrorKind::DiskFull, ErrorCode::DiskFull),
            (SaveErrorKind::Internal, ErrorCode::Internal),
        ];
        for (kind, code) in cases {
            let failure = SaveFailure::from(SaveError::new(kind, "m"));
            assert_eq!((failure.code, failure.message.as_str()), (code, "m"));
        }
    }

    #[test]
    fn io_errors_classify_as_disk_full_or_internal() {
        let full = io::Error::from_raw_os_error(ERROR_DISK_FULL.0 as i32);
        assert_eq!(SaveError::from_io("x", &full).kind, SaveErrorKind::DiskFull);
        let denied = io::Error::from_raw_os_error(5);
        assert_eq!(
            SaveError::from_io("x", &denied).kind,
            SaveErrorKind::Internal
        );
        let mp4 = Mp4Error::Io {
            path: PathBuf::from("c"),
            source: io::Error::from_raw_os_error(ERROR_HANDLE_DISK_FULL.0 as i32),
        };
        assert_eq!(SaveError::from_mp4(&mp4).kind, SaveErrorKind::DiskFull);
        assert_eq!(
            SaveError::from_mp4(&Mp4Error::EmptySelection).kind,
            SaveErrorKind::Internal
        );
    }
}
