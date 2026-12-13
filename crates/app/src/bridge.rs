use hindsight_core::control::{ControlHandler, ErrorCode, SaveFailure, SaveOutcome, StatusInfo};

pub struct RecorderBridge {
    buffer_seconds: u32,
}

impl RecorderBridge {
    pub fn new(buffer_minutes: u32) -> Self {
        Self {
            buffer_seconds: buffer_minutes * 60,
        }
    }
}

impl ControlHandler for RecorderBridge {
    fn status(&self) -> StatusInfo {
        StatusInfo {
            recording: false,
            paused: false,
            buffer_seconds: self.buffer_seconds,
        }
    }

    fn save_clip(&self, _seconds: u32) -> Result<SaveOutcome, SaveFailure> {
        Err(SaveFailure {
            code: ErrorCode::NotRecording,
            message: "The recorder is not running yet.".to_string(),
        })
    }
}
