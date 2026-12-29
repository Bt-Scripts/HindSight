use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{App, AppEvent, ClickAction};
use crate::notice::Notice;
use crate::share;

pub(super) fn clear_leftovers(dir: PathBuf) {
    let spawned = std::thread::Builder::new().name("download-cleanup".into()).spawn(move || share::clear_leftovers(&dir));
    if let Err(e) = spawned {
        tracing::warn!("starting download cleanup: {e}");
    }
}

impl App {
    pub(super) fn fetch_clip(&mut self, clip: PathBuf) {
        if self.downloads.contains_key(&clip) {
            return;
        }
        self.downloads.insert(clip.clone(), 0);
        let sharer = Arc::clone(&self.sharer);
        let notifier = self.notifier.clone();
        let worker_clip = clip.clone();
        let spawned = std::thread::Builder::new().name("clip-download".into()).spawn(move || {
            let result = sharer.fetch(&worker_clip, &|percent| {
                notifier.send(AppEvent::FetchProgress { clip: worker_clip.clone(), percent });
            });
            notifier.send(AppEvent::Fetched { clip: worker_clip, result });
        });
        if let Err(e) = spawned {
            self.fetch_finished(clip, Err(format!("The download could not start: {e}")));
        }
    }

    pub(super) fn fetch_progress(&mut self, clip: &Path, percent: u8) {
        self.downloads.insert(clip.to_path_buf(), percent);
        if let Some(window) = &self.window {
            window.fetch_progress(clip, percent);
        }
    }

    pub(super) fn fetch_finished(&mut self, clip: PathBuf, result: Result<(), String>) {
        self.downloads.remove(&clip);
        let name = clip.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match &result {
            Ok(()) => tracing::info!("downloaded {name}"),
            Err(e) => tracing::warn!("downloading {name}: {e}"),
        }
        if let Some(window) = &self.window {
            window.fetch_finished(clip, result);
            return;
        }
        match result {
            Ok(()) => self.notify(Notice { title: "Clip downloaded".into(), body: name }, ClickAction::Reveal(clip)),
            Err(e) => self.notify(Notice { title: "Could not download the clip".into(), body: e }, ClickAction::None),
        }
    }
}
