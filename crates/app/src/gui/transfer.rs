use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::model::{ShareOutcome, UiCommand};
use super::state::WindowState;
use crate::share::ShareStage;

#[derive(Debug, Default)]
pub struct Transfers {
    uploads: HashMap<PathBuf, ShareStage>,
    downloads: HashMap<PathBuf, u8>,
    copying: Option<PathBuf>,
}

impl Transfers {
    pub fn label(&self) -> Option<String> {
        let active = self.uploads.values().max_by_key(|stage| rank(**stage));
        match active {
            Some(ShareStage::Sending(percent)) => Some(format!("Uploading {percent}%")),
            Some(ShareStage::Finishing) => Some("Uploaded 100% \u{00B7} waiting for the link\u{2026}".to_string()),
            Some(ShareStage::Preparing) => Some("Preparing the upload\u{2026}".to_string()),
            None => self.quiet_label(),
        }
    }

    fn quiet_label(&self) -> Option<String> {
        let download = self.downloads.values().max().map(|percent| format!("Downloading {percent}%"));
        download.or_else(|| self.copying.as_ref().map(|_| "Copying\u{2026}".to_string()))
    }

    pub fn is_downloading(&self, clip: &Path) -> bool {
        self.downloads.contains_key(clip)
    }

    pub fn download_label(&self, clip: &Path) -> Option<String> {
        self.downloads.get(clip).map(|percent| format!("Downloading {percent}%"))
    }

    pub fn downloading(&mut self, clip: PathBuf, percent: u8) {
        self.downloads.insert(clip, percent);
    }

    pub fn downloaded(&mut self, clip: &Path) {
        self.downloads.remove(clip);
    }
}

fn rank(stage: ShareStage) -> (u8, u8) {
    match stage {
        ShareStage::Preparing => (0, 0),
        ShareStage::Sending(percent) => (1, percent),
        ShareStage::Finishing => (2, 0),
    }
}

pub fn button_label(stage: ShareStage) -> String {
    match stage {
        ShareStage::Preparing => "Preparing\u{2026}".to_string(),
        ShareStage::Sending(percent) => format!("Uploading {percent}%"),
        ShareStage::Finishing => "Finishing\u{2026}".to_string(),
    }
}

impl WindowState {
    pub fn copy_clip(&mut self, path: &Path) {
        self.transfers.copying = Some(path.to_path_buf());
        self.emit(UiCommand::CopyClip(path.to_path_buf()));
        self.invalidate();
    }

    pub fn copy_finished(&mut self, clip: &Path, result: Result<(), String>) {
        if self.transfers.copying.as_deref() == Some(clip) {
            self.transfers.copying = None;
        }
        match result {
            Ok(()) => self.show_snack("File copied to the clipboard"),
            Err(message) => self.error_dialog("Could not copy the clip", &anyhow::anyhow!(message)),
        }
        self.invalidate();
    }

    pub fn share_clip(&mut self, path: &Path) {
        if self.transfers.uploads.contains_key(path) {
            self.show_snack("Already uploading this clip");
            return;
        }
        self.emit(UiCommand::ShareClip(path.to_path_buf()));
        self.share_stage(path.to_path_buf(), ShareStage::Preparing);
    }

    pub fn share_stage(&mut self, clip: PathBuf, stage: ShareStage) {
        self.transfers.uploads.insert(clip, stage);
        self.sync_player_upload();
        self.invalidate();
    }

    pub fn share_finished(&mut self, clip: Option<&Path>, outcome: ShareOutcome, show: bool) {
        if let Some(clip) = clip {
            self.transfers.uploads.remove(clip);
        }
        self.sync_player_upload();
        match outcome {
            ShareOutcome::Done(text) if show => self.show_snack(&text),
            ShareOutcome::Failed(message) if show => {
                self.error_dialog("Could not upload the clip", &anyhow::anyhow!(message));
            }
            _ => {}
        }
        self.invalidate();
    }

    pub fn sync_player_upload(&mut self) {
        if let Some(player) = self.player.as_mut() {
            player.upload = self.transfers.uploads.get(&player.clip.path).copied();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uploads(stages: &[ShareStage]) -> Transfers {
        let uploads = stages.iter().enumerate().map(|(n, stage)| (PathBuf::from(format!("{n}.mp4")), *stage)).collect();
        Transfers { uploads, ..Transfers::default() }
    }

    #[test]
    fn the_label_follows_an_upload_to_the_end() {
        assert_eq!(Transfers::default().label(), None);
        assert_eq!(uploads(&[ShareStage::Preparing]).label().as_deref(), Some("Preparing the upload\u{2026}"));
        assert_eq!(uploads(&[ShareStage::Sending(0)]).label().as_deref(), Some("Uploading 0%"));
        assert_eq!(uploads(&[ShareStage::Sending(43)]).label().as_deref(), Some("Uploading 43%"));
        assert!(uploads(&[ShareStage::Finishing]).label().unwrap().starts_with("Uploaded 100%"));
    }

    #[test]
    fn a_running_upload_is_shown_over_a_waiting_one_and_over_a_copy() {
        let both = Transfers { copying: Some("c.mp4".into()), ..uploads(&[ShareStage::Preparing, ShareStage::Sending(7)]) };
        assert_eq!(both.label().as_deref(), Some("Uploading 7%"));
        let copy = Transfers { copying: Some("c.mp4".into()), ..Transfers::default() };
        assert_eq!(copy.label().as_deref(), Some("Copying\u{2026}"));
    }

    #[test]
    fn a_download_is_labelled_until_it_ends() {
        let clip = Path::new("d.mp4");
        let mut transfers = Transfers { copying: Some("c.mp4".into()), ..Transfers::default() };
        transfers.downloading(clip.to_path_buf(), 43);
        assert!(transfers.is_downloading(clip));
        assert_eq!(transfers.label().as_deref(), Some("Downloading 43%"));
        assert_eq!(transfers.download_label(clip).as_deref(), Some("Downloading 43%"));
        assert_eq!(transfers.download_label(Path::new("other.mp4")), None);
        transfers.downloaded(clip);
        assert_eq!(transfers.label().as_deref(), Some("Copying\u{2026}"));
    }
}
