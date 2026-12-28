use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::audio::AudioError;
use crate::buffer::error::BufferError;
use crate::buffer::index::{ChunkKey, TrackId};

#[derive(Debug, Error)]
pub enum Mp4Error {
    #[error("buffer error: {0}")]
    Buffer(#[from] BufferError),
    #[error("audio error: {0}")]
    Audio(#[from] AudioError),
    #[error("i/o error on {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the selection contains no chunks")]
    EmptySelection,
    #[error("chunk {0:?} has no video samples")]
    ChunkWithoutVideo(ChunkKey),
    #[error("the first video sample is not a key frame")]
    FirstSampleNotKeyframe,
    #[error("chunk {0:?} has a different stream format than the first chunk")]
    FormatChange(ChunkKey),
    #[error("samples of track {1:?} in chunk {0:?} are not contiguous in the file")]
    NonContiguous(ChunkKey, TrackId),
    #[error("source file {} is shorter than its index claims", path.display())]
    ShortSource { path: PathBuf },
    #[error("invalid SPS: {0}")]
    InvalidSps(&'static str),
    #[error("invalid PPS: {0}")]
    InvalidPps(&'static str),
    #[error("invalid audio configuration: {0}")]
    InvalidAudioConfig(&'static str),
    #[error("the clip file is damaged: {0}")]
    Malformed(&'static str),
    #[error("trimming is not supported for {0}")]
    Unsupported(&'static str),
    #[error("value out of range: {0}")]
    OutOfRange(&'static str),
}

impl Mp4Error {
    pub fn io(path: &Path) -> impl FnOnce(io::Error) -> Mp4Error + '_ {
        move |source| Mp4Error::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}
