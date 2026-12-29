use hindsight_core::control::ErrorCode;
use hindsight_core::library::{ShareCopies, copy_file_to_clipboard};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{App, AppEvent, ClickAction};
use crate::clipboard;
use crate::gui::ShareOutcome;
use crate::notice::{self, Notice, SharedClip};
use crate::share::{ShareError, ShareStage, Shared, now_secs};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareOrigin {
    StreamDeck,
    Window,
}

pub(super) fn prune_copies(copies: &Arc<ShareCopies>) {
    let copies = Arc::clone(copies);
    let spawned = std::thread::Builder::new().name("share-prune".into()).spawn(move || copies.prune_old());
    if let Err(e) = spawned {
        tracing::warn!("starting share copy cleanup: {e}");
    }
}

impl App {
    pub(super) fn copy_clip(&mut self, clip: PathBuf) {
        self.copying = Some(clip.clone());
        let copies = Arc::clone(&self.copies);
        let notifier = self.notifier.clone();
        let worker_clip = clip.clone();
        let spawned = std::thread::Builder::new().name("clip-copy".into()).spawn(move || {
            let result = copies.prepare(&worker_clip).map_err(|e| e.to_string());
            notifier.send(AppEvent::CopyReady { clip: worker_clip, result });
        });
        if let Err(e) = spawned {
            self.copy_ready(clip, Err(format!("The copy could not start: {e}")));
        }
    }

    pub(super) fn copy_ready(&mut self, clip: PathBuf, result: Result<PathBuf, String>) {
        if self.copying.as_ref() != Some(&clip) {
            return;
        }
        self.copying = None;
        let copied = result.and_then(|file| {
            copy_file_to_clipboard(self.hwnd, &file).map_err(|e| e.to_string())?;
            self.copies.keep_for_clipboard(&file);
            Ok(())
        });
        if let Err(e) = &copied {
            tracing::warn!("copying {}: {e}", clip.display());
        }
        match &self.window {
            Some(window) => window.copy_finished(clip, copied),
            None => {
                if let Err(e) = copied {
                    self.notify(Notice { title: "Could not copy the clip".into(), body: e }, ClickAction::None);
                }
            }
        }
    }

    pub(super) fn share_stage(&mut self, clip: &Path, stage: ShareStage) {
        self.uploads.insert(clip.to_path_buf(), stage);
        if let Some(window) = &self.window {
            window.share_stage(clip, stage);
        }
    }

    pub(super) fn share_clip(&mut self, clip: PathBuf) {
        let sharer = Arc::clone(&self.sharer);
        let notifier = self.notifier.clone();
        let worker_clip = clip.clone();
        let spawned = std::thread::Builder::new().name("clip-upload".into()).spawn(move || {
            let result = sharer.share(&worker_clip, &|stage| {
                notifier.send(AppEvent::ShareStage { clip: worker_clip.clone(), stage });
            });
            notifier.send(AppEvent::Shared { clip: Some(worker_clip), origin: ShareOrigin::Window, result });
        });
        if let Err(e) = spawned {
            tracing::error!("starting upload: {e}");
            let failure = ShareError::new(ErrorCode::Internal, "The upload could not start.");
            self.share_finished(Some(clip), ShareOrigin::Window, Err(failure));
        }
    }

    pub(super) fn share_finished(&mut self, clip: Option<PathBuf>, origin: ShareOrigin, result: Result<Shared, ShareError>) {
        if let Some(clip) = &clip {
            self.uploads.remove(clip);
        }
        match result {
            Ok(shared) => self.share_succeeded(clip, origin, &shared),
            Err(failure) => {
                tracing::warn!("clip upload failed ({origin:?}): {:?} {}", failure.code, failure.message);
                let shown_in_window = origin == ShareOrigin::Window && self.window.is_some();
                if let Some(window) = &self.window {
                    window.share_finished(clip.as_deref(), ShareOutcome::Failed(failure.message.clone()), shown_in_window);
                }
                if !shown_in_window {
                    self.notify(notice::share_failed(&failure.message), ClickAction::None);
                }
            }
        }
    }

    fn share_succeeded(&mut self, clip: Option<PathBuf>, origin: ShareOrigin, shared: &Shared) {
        tracing::info!("clip link ready ({origin:?}, reused {})", shared.reused);
        let copied = match clipboard::set_text(self.hwnd, &shared.url) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("copying clip link: {e:#}");
                false
            }
        };
        let name = clip
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Clip".to_string());
        let summary = SharedClip {
            name: &name,
            reused: shared.reused,
            expires_at: shared.expires_at,
            dm_error: shared.dm_error.as_deref(),
            copied,
        };
        let shown = notice::clip_shared(&summary, now_secs());
        let snack = window_snack(copied, shared.dm_error.is_some());
        let in_window = origin == ShareOrigin::Window && self.window.is_some();
        if let Some(window) = &self.window {
            window.share_finished(clip.as_deref(), ShareOutcome::Done(snack.to_string()), in_window);
        }
        self.clips_changed();
        if !in_window || shared.dm_error.is_some() {
            self.notify(shown, ClickAction::None);
        }
    }
}

fn window_snack(copied: bool, dm_failed: bool) -> &'static str {
    match (copied, dm_failed) {
        (true, false) => "Link copied to the clipboard",
        (true, true) => "Link copied \u{00B7} the Discord DM was not sent",
        (false, _) => "Uploaded, but the link could not be copied",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_snack_mentions_what_went_wrong() {
        assert_eq!(window_snack(true, false), "Link copied to the clipboard");
        assert!(window_snack(true, true).contains("DM was not sent"));
        assert!(window_snack(false, false).contains("could not be copied"));
    }
}
