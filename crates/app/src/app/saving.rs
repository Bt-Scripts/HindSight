use hindsight_core::control::{ControlHandler, SaveFailure, SaveOutcome};
use hindsight_core::recorder::RecorderStatus;
use std::sync::Arc;

use super::autosave::{Fire, Snapshot};
use super::{App, AppEvent, ClickAction};
use crate::notice::{self, SaveReason};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSave {
    seconds: u32,
    reason: SaveReason,
}

impl App {
    pub(super) fn request_save(&mut self, seconds: u32, reason: SaveReason) {
        if self.saving {
            if matches!(reason, SaveReason::AppClosed { .. }) {
                tracing::info!("a save is running, the auto-save will follow it");
                self.pending_save = Some(PendingSave { seconds, reason });
            }
            return;
        }
        let bridge = Arc::clone(&self.bridge);
        let notifier = self.notifier.clone();
        let spawned = std::thread::Builder::new()
            .name("save-request".into())
            .spawn(move || {
                let result = bridge.save_clip(seconds);
                notifier.send(AppEvent::SaveFinished { requested: seconds, reason, result });
            });
        match spawned {
            Ok(_) => self.saving = true,
            Err(e) => tracing::error!("starting save: {e}"),
        }
    }

    pub(super) fn save_finished(&mut self, requested: u32, reason: SaveReason, result: Result<SaveOutcome, SaveFailure>) {
        self.saving = false;
        match result {
            Ok(outcome) => self.save_succeeded(requested, &reason, outcome),
            Err(failure) => {
                tracing::warn!("save failed ({reason:?}): {:?} {}", failure.code, failure.message);
                self.notify(notice::save_failed(&failure), ClickAction::OpenClips);
            }
        }
        if let Some(next) = self.pending_save.take() {
            self.request_save(next.seconds, next.reason);
        }
    }

    fn save_succeeded(&mut self, requested: u32, reason: &SaveReason, outcome: SaveOutcome) {
        tracing::info!("clip saved ({reason:?}): {}", outcome.path.display());
        let bytes = std::fs::metadata(&outcome.path).ok().map(|m| m.len());
        let shown = notice::save_succeeded(&outcome, requested, bytes, reason);
        if matches!(reason, SaveReason::AppClosed { .. }) {
            self.autosave = self.autosave.with_saved(outcome.seconds);
            self.push_window_status();
        }
        if let Some(window) = &self.window {
            window.refresh_clips();
            window.thumbnails_updated();
        }
        self.notify(shown, ClickAction::Reveal(outcome.path));
    }

    pub(super) fn watch_autosave(&mut self, status: Option<&RecorderStatus>) {
        let snapshot = status.map(Snapshot::of);
        let (next, fire) = self.autosave.observe(snapshot.as_ref(), self.config.capture.autosave_armed());
        self.autosave = next;
        if let Some(fire) = fire {
            self.auto_save(fire);
        }
    }

    fn auto_save(&mut self, fire: Fire) {
        let seconds = self.config.capture.autosave_clip_seconds(self.config.buffer.minutes);
        tracing::info!("{} closed, auto-saving the last {}", fire.target, notice::clock(seconds));
        self.request_save(seconds, SaveReason::AppClosed { target: fire.target });
    }

    pub(super) fn autosaved_seconds(&self) -> Option<u32> {
        self.autosave.saved_while_waiting().filter(|_| self.config.capture.autosave_armed())
    }
}
