use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::audio::AudioError;
use crate::mp4::Mp4Error;

#[derive(Debug, Error)]
pub enum LibraryError {
    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid MP4: {0}")]
    Probe(&'static str),
    #[error("{context} failed: {source}")]
    Windows {
        context: &'static str,
        #[source]
        source: windows::core::Error,
    },
    #[error("media foundation start-up failed: {0}")]
    MediaFoundation(#[from] AudioError),
    #[error("the clip has no decodable video frame")]
    NoVideoFrame,
    #[error("unexpected video frame layout: {0}")]
    FrameLayout(&'static str),
    #[error("failed to spawn library thread: {0}")]
    Spawn(#[source] io::Error),
    #[error("the clipboard is busy")]
    ClipboardBusy,
    #[error("the file operation was cancelled")]
    Aborted,
    #[error("the parent window handle is not valid")]
    InvalidWindow,
    #[error("the microphone could not be mixed in: {0}")]
    Mix(#[source] Mp4Error),
    #[error("the clip changed while it was being prepared, try again")]
    ClipChanged,
    #[error("path is not usable here: {0}")]
    BadPath(PathBuf),
}

pub type LibraryResult<T> = Result<T, LibraryError>;

impl LibraryError {
    pub fn io(path: &Path) -> impl FnOnce(io::Error) -> LibraryError + '_ {
        move |source| LibraryError::Io {
            path: path.to_path_buf(),
            source,
        }
    }

    pub fn hresult(&self) -> Option<i32> {
        match self {
            LibraryError::Windows { source, .. } => Some(source.code().0),
            _ => None,
        }
    }
}

pub(crate) trait WinContext<T> {
    fn ctx(self, context: &'static str) -> LibraryResult<T>;
}

impl<T> WinContext<T> for windows::core::Result<T> {
    fn ctx(self, context: &'static str) -> LibraryResult<T> {
        self.map_err(|source| LibraryError::Windows { context, source })
    }
}
