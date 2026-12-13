use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use super::index::TrackId;
use super::index::codec::IndexError;

#[derive(Debug, Error)]
pub enum BufferError {
    #[error("i/o error on {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("chunk index error: {0}")]
    Index(#[from] IndexError),
    #[error("track {0:?} is not part of this chunk")]
    UnknownTrack(TrackId),
    #[error("too many audio tracks: {0}")]
    TooManyAudioTracks(usize),
    #[error("sample of {0} bytes does not fit the index")]
    SampleTooLarge(usize),
    #[error("chunk has no video samples")]
    NoVideoSamples,
}

impl BufferError {
    pub fn io(path: &Path) -> impl FnOnce(io::Error) -> BufferError + '_ {
        move |source| BufferError::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}
