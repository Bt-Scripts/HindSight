use hindsight_core::control::{
    ControlHandler, ErrorCode, SaveFailure, SaveOutcome, StatusInfo, UploadOutcome,
};
use hindsight_core::recorder::{RecorderControl, RecorderHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use crate::share::{ShareError, ShareStage, Shared, Sharer};

pub type UploadReport = Box<dyn Fn(Option<PathBuf>, Result<Shared, ShareError>) + Send + Sync>;
pub type StageReport = Box<dyn Fn(&Path, ShareStage) + Send + Sync>;

pub struct RecorderBridge {
    control: RwLock<Option<RecorderControl>>,
    buffer_seconds: u32,
    sharer: Arc<Sharer>,
    on_upload: UploadReport,
    on_stage: StageReport,
}

impl RecorderBridge {
    pub fn new(buffer_minutes: u32, sharer: Arc<Sharer>, on_upload: UploadReport, on_stage: StageReport) -> Self {
        Self {
            control: RwLock::new(None),
            buffer_seconds: buffer_minutes * 60,
            sharer,
            on_upload,
            on_stage,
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

    fn upload_latest(&self) -> Result<UploadOutcome, SaveFailure> {
        if self.sharer.is_busy() {
            let busy = ShareError::new(ErrorCode::Busy, "Another clip is still uploading. Try again when it finishes.");
            (self.on_upload)(None, Err(busy.clone()));
            return Err(busy.into());
        }
        let clip = self.sharer.latest_clip();
        let result = clip.clone().and_then(|path| self.sharer.share(&path, &|stage| (self.on_stage)(&path, stage)));
        (self.on_upload)(clip.as_ref().ok().cloned(), result.clone());
        let path = clip?;
        let shared = result?;
        Ok(UploadOutcome { path, url: shared.url, reused: shared.reused })
    }
}
