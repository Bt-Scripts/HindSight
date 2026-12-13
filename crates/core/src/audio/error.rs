use thiserror::Error;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("{context} failed: {source}")]
    Windows {
        context: &'static str,
        #[source]
        source: windows::core::Error,
    },
    #[error("unsupported mix format: {0}")]
    UnsupportedFormat(String),
    #[error("invalid AAC bitrate {0} kbps, expected 96, 128, 160 or 192")]
    InvalidBitrate(u32),
    #[error("no AAC encoder MFT is available on this system")]
    EncoderUnavailable,
    #[error("invalid AAC user data: {0}")]
    InvalidUserData(&'static str),
    #[error("unsupported AudioSpecificConfig: {0}")]
    UnsupportedAsc(&'static str),
    #[error("PCM block must hold interleaved stereo samples, got {0} values")]
    OddSampleCount(usize),
    #[error("ADTS frame too large: {0} bytes")]
    AdtsFrameTooLarge(usize),
    #[error("failed to spawn audio thread: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("audio thread ended before reporting start-up")]
    StartupLost,
    #[error("audio thread panicked")]
    ThreadPanicked,
}

pub type AudioResult<T> = Result<T, AudioError>;

pub(crate) trait WinContext<T> {
    fn ctx(self, context: &'static str) -> AudioResult<T>;
}

impl<T> WinContext<T> for windows::core::Result<T> {
    fn ctx(self, context: &'static str) -> AudioResult<T> {
        self.map_err(|source| AudioError::Windows { context, source })
    }
}

impl AudioError {
    pub fn hresult(&self) -> Option<windows::core::HRESULT> {
        match self {
            Self::Windows { source, .. } => Some(source.code()),
            _ => None,
        }
    }
}
