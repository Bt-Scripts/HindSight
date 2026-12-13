use hindsight_core::control::{ControlHandler, ErrorCode, SaveFailure, SaveOutcome, StatusInfo};
use hindsight_core::recorder::{RecorderControl, RecorderHandle};
use std::path::PathBuf;
use std::sync::{PoisonError, RwLock};

pub struct RecorderBridge {
    control: RwLock<Option<RecorderControl>>,
    buffer_seconds: u32,
}

impl RecorderBridge {
    pub fn new(buffer_minutes: u32) -> Self {
        Self {
            control: RwLock::new(None),
            buffer_seconds: buffer_minutes * 60,
        }
    }

    pub fn attach(&self, recorder: RecorderHandle, clips_dir: PathBuf) {
        let mut slot = self.control.write().unwrap_or_else(PoisonError::into_inner);
        *slot = Some(RecorderControl { recorder, clips_dir });
    }

    pub fn detach(&self) {
        let mut slot = self.control.write().unwrap_or_else(PoisonError::into_inner);
        *slot = None;
    }

    fn current(&self) -> Option<RecorderControl> {
        self.control.read().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl ControlHandler for RecorderBridge {
    fn status(&self) -> StatusInfo {
        match self.current() {
            Some(control) => control.status(),
            None => StatusInfo {
                recording: false,
                paused: false,
                buffer_seconds: self.buffer_seconds,
            },
        }
    }

    fn save_clip(&self, seconds: u32) -> Result<SaveOutcome, SaveFailure> {
        match self.current() {
            Some(control) => control.save_clip(seconds),
            None => Err(SaveFailure {
                code: ErrorCode::NotRecording,
                message: "The recorder is still starting.".to_string(),
            }),
        }
    }
}
