use std::path::{Path, PathBuf};

use super::model::UiCommand;
use super::state::WindowState;
use super::ui::Page;

impl WindowState {
    pub fn open_card(&mut self, index: usize) {
        match self.clips.items.get(index) {
            Some(item) if item.is_remote() => {
                let path = item.path.clone();
                self.fetch_clip(path);
            }
            _ => self.open_player(index),
        }
    }

    fn fetch_clip(&mut self, clip: PathBuf) {
        self.play_when_fetched = Some(clip.clone());
        if self.transfers.is_downloading(&clip) {
            self.show_snack("Already downloading this clip");
            return;
        }
        self.fetch_progress(clip.clone(), 0);
        self.emit(UiCommand::FetchClip(clip));
    }

    pub fn fetch_progress(&mut self, clip: PathBuf, percent: u8) {
        self.transfers.downloading(clip, percent);
        self.invalidate();
    }

    pub fn fetch_finished(&mut self, clip: &Path, result: Result<(), String>) {
        self.transfers.downloaded(clip);
        self.gfx.forget_thumbnail(clip);
        self.refresh_clips();
        let wanted = self.play_when_fetched.as_deref() == Some(clip);
        if wanted {
            self.play_when_fetched = None;
        }
        match result {
            Ok(()) => self.show_fetched(clip, wanted),
            Err(message) => self.error_dialog("Could not download the clip", &anyhow::anyhow!(message)),
        }
        self.invalidate();
    }

    fn show_fetched(&mut self, clip: &Path, wanted: bool) {
        let free = self.page == Page::Clips && self.player.is_none() && self.overlay.is_none();
        let index = self.clips.items.iter().position(|item| item.path == clip);
        match index {
            Some(index) if wanted && free => self.open_player(index),
            _ => self.show_snack("Clip downloaded"),
        }
    }
}
