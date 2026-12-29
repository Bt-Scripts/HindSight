use anyhow::Result;
use std::path::{Path, PathBuf};

use super::geom::Rect;
use super::gfx::Icon;
use super::model::{ClipItem, StatusModel, UiCommand};
use super::overlay::{Dialog, DialogAction, Menu, MenuAction, MenuItem, Overlay};
use super::pages::clips::SortMode;
use super::pages::player::Player;
use super::pages::settings_model::{
    ENCODERS, apply_clips_dir, apply_encoder, apply_seg, apply_switch, needs_restart,
};
use super::pages::source_model::SourceRow;
use super::state::{Deferred, NOTE_MS, NOTE_TIMER, SNACK_MS, SNACK_TIMER, TRIM_POLL_MS, TRIM_TIMER, WindowState};
use super::trim_job::{Poll, TrimJob};
use super::ui::{Field, Id, Page};
use crate::config::Config;

impl WindowState {
    pub fn activate(&mut self, id: Id) {
        match id {
            Id::Nav(page) => self.navigate(page),
            Id::SaveClip => self.emit(UiCommand::SaveClip),
            Id::PauseResume => self.emit(UiCommand::TogglePause),
            Id::Sort => self.open_sort_menu(),
            Id::OpenFolder | Id::OpenClips => self.emit(UiCommand::OpenClipsFolder),
            Id::Card(index) => self.open_card(index),
            Id::Back => self.close_player(),
            Id::PlayPause | Id::Video => self.video_clicked(),
            Id::Mute => {
                if let Some(player) = self.player.as_mut() {
                    player.toggle_mute();
                }
            }
            Id::Reveal => self.with_player_path(|state, path| state.backend.reveal(path)),
            Id::CopyFile => self.with_player_path(|state, path| state.copy_clip(path)),
            Id::ShareLink => self.with_player_path(|state, path| state.share_clip(path)),
            Id::Delete => self.with_player_path(|state, path| state.confirm_delete(path)),
            Id::Trim | Id::TrimCancel if self.trim_job.is_none() => {
                if let Some(player) = self.player.as_mut() {
                    player.toggle_trim();
                }
            }
            Id::TrimSaveNew => self.start_trim(false),
            Id::TrimReplace if self.trim_job.is_none() => self.confirm_replace(),
            Id::Trim | Id::TrimCancel | Id::TrimReplace | Id::TrimBar => {}
            Id::Seg(field, index) => {
                let next = apply_seg(&self.config, field, usize::from(index), WindowState::native_size());
                self.change_config(next, Some(field));
            }
            Id::Switch(field) => {
                let next = apply_switch(&self.config, field);
                self.change_config(next, Some(field));
            }
            Id::Encoder => self.open_encoder_menu(),
            Id::Source => self.open_sources(),
            Id::SourceScreen(index) => self.pick_source(SourceRow::Screen(usize::from(index))),
            Id::SourceApp(index) => self.pick_source(SourceRow::App(usize::from(index))),
            Id::SourcesRefresh => self.refresh_sources(),
            Id::ShortcutChange => {
                self.end_capture();
                self.settings.capturing = true;
                self.settings.capture_hint = None;
            }
            Id::ShortcutCancel | Id::PttCancel => self.end_capture(),
            Id::PttChange => {
                self.end_capture();
                self.settings.capturing_ptt = true;
            }
            Id::PickFolder => self.deferred = Some(Deferred::PickFolder(self.clips_dir())),
            Id::InstallPlugin => {
                self.emit(UiCommand::InstallPlugin);
                self.show_snack("Plugin installer started");
            }
            Id::CopyToken => {
                self.emit(UiCommand::CopyToken);
                self.show_snack("Token copied to the clipboard");
            }
            Id::OpenLogs => self.emit(UiCommand::OpenLogs),
            Id::OpenConfig => self.emit(UiCommand::OpenSettingsFile),
            Id::MenuItem(index) => self.run_menu(usize::from(index)),
            Id::Backdrop => {
                if matches!(self.overlay, Some(Overlay::Menu(_) | Overlay::Sources(_))) {
                    self.close_overlay();
                }
            }
            Id::DialogConfirm => self.run_dialog(),
            Id::DialogCancel => self.close_overlay(),
            Id::Scrollbar(_) | Id::Scrubber | Id::Volume | Id::Popover => {}
        }
        self.invalidate();
    }

    fn with_player_path(&mut self, run: impl FnOnce(&mut Self, &Path)) {
        if let Some(path) = self.player.as_ref().map(|p| p.clip.path.clone()) {
            run(self, &path);
        }
    }

    fn navigate(&mut self, page: Page) {
        self.close_overlay();
        self.close_player();
        self.end_capture();
        if page == Page::Settings && self.page != Page::Settings {
            self.reload_sources();
        }
        self.page = page;
    }

    pub fn open_player(&mut self, index: usize) {
        let Some(clip) = self.clips.items.get(index).cloned() else {
            return;
        };
        self.close_overlay();
        let opened = self.video.open(self.hwnd, &clip.path);
        self.player = Some(Player::new(clip, opened));
        self.anim.snap(super::anim::AnimKey::Levels, 0.0);
        self.sync_player_upload();
        self.load_levels();
        self.input.focus = None;
        self.invalidate();
    }

    pub fn close_player(&mut self) {
        if self.player.take().is_some() {
            self.input.focus = None;
            self.invalidate();
        }
    }

    fn open_sort_menu(&mut self) {
        let Some(anchor) = self.input.rect_of(Id::Sort) else {
            return;
        };
        let items = SortMode::ALL
            .iter()
            .map(|&mode| MenuItem { checked: mode == self.clips.sort, ..MenuItem::new(mode.label(), MenuAction::Sort(mode)) })
            .collect();
        self.open_menu(items, anchor, true, anchor.w, Some(Id::Sort));
    }

    fn open_encoder_menu(&mut self) {
        let Some(anchor) = self.input.rect_of(Id::Encoder) else {
            return;
        };
        let current = self.config.video.encoder;
        let items = ENCODERS
            .iter()
            .map(|&(choice, label)| MenuItem { checked: choice == current, ..MenuItem::new(label, MenuAction::Encoder(choice)) })
            .collect();
        self.open_menu(items, anchor, true, anchor.w, Some(Id::Encoder));
    }

    pub fn open_card_menu(&mut self, index: usize, x: f32, y: f32) {
        let item = |label: &str, icon: Icon, action: MenuAction| MenuItem { icon: Some(icon), ..MenuItem::new(label, action) };
        let is_remote = self.clips.items.get(index).is_some_and(ClipItem::is_remote);
        let remote_items = || vec![
            item("Download and play", Icon::Play, MenuAction::Play(index)),
            item("Copy share link", Icon::External, MenuAction::Share(index)),
            MenuItem { danger: true, separator_before: true, ..item("Remove from list", Icon::Trash, MenuAction::Delete(index)) },
        ];
        let local_items = || vec![
            item("Play", Icon::Play, MenuAction::Play(index)),
            item("Show in folder", Icon::Folder, MenuAction::Reveal(index)),
            item("Copy file", Icon::Copy, MenuAction::Copy(index)),
            item("Copy share link", Icon::External, MenuAction::Share(index)),
            MenuItem { danger: true, separator_before: true, ..item("Delete", Icon::Trash, MenuAction::Delete(index)) },
        ];
        let items = if is_remote { remote_items() } else { local_items() };
        self.clips.active_card = Some(index);
        let width = self.px(200.0);
        self.open_menu(items, Rect::new(x, y, 0.0, 0.0), false, width, None);
    }

    fn open_menu(&mut self, items: Vec<MenuItem>, anchor: Rect, below: bool, min_width: f32, owner: Option<Id>) {
        self.overlay = Some(Overlay::Menu(Menu { items, anchor, below, min_width, highlight: None, owner }));
        self.invalidate();
    }

    pub fn close_overlay(&mut self) {
        self.overlay = None;
        self.clips.active_card = None;
        self.invalidate();
    }

    pub fn run_menu(&mut self, index: usize) {
        let action = match &self.overlay {
            Some(Overlay::Menu(menu)) => menu.items.get(index).map(|i| i.action),
            _ => None,
        };
        self.close_overlay();
        let Some(action) = action else {
            return;
        };
        let path_of = |state: &Self, i: usize| state.clips.items.get(i).map(|c| c.path.clone());
        match action {
            MenuAction::Sort(mode) => {
                self.clips.set_sort(mode);
                self.clips.scroll.target = 0.0;
            }
            MenuAction::Encoder(choice) => {
                let next = apply_encoder(&self.config, choice);
                self.change_config(next, Some(Field::Encoder));
            }
            MenuAction::Play(i) => self.open_card(i),
            MenuAction::Reveal(i) => {
                if let Some(path) = path_of(self, i) {
                    self.backend.reveal(&path);
                }
            }
            MenuAction::Copy(i) => {
                if let Some(path) = path_of(self, i) {
                    self.copy_clip(&path);
                }
            }
            MenuAction::Share(i) => {
                if let Some(path) = path_of(self, i) {
                    self.share_clip(&path);
                }
            }
            MenuAction::Delete(i) => {
                if let Some(path) = path_of(self, i) {
                    self.confirm_delete(&path);
                }
            }
        }
    }

    fn confirm_delete(&mut self, path: &Path) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let upload = self.clips.items.iter().find(|c| c.path == path).and_then(|c| c.upload);
        let is_remote = upload.is_some_and(|u| !u.local);
        let body = match upload {
            Some(_) if is_remote => "It stays on the server until its time runs out.",
            Some(_) => "It moves to the Recycle Bin. The server copy stays listed.",
            None => "It will be moved to the Recycle Bin.",
        };
        let (title, confirm, action) = if is_remote {
            ("Remove this clip from the list?", "Remove", DialogAction::ForgetUpload(path.to_path_buf()))
        } else {
            ("Delete this clip?", "Delete", DialogAction::Delete(path.to_path_buf()))
        };
        self.overlay = Some(Overlay::Dialog(Dialog {
            title: title.to_string(),
            emphasis: name,
            body: body.to_string(),
            confirm: Some(confirm.to_string()),
            action,
        }));
        self.input.focus = Some(Id::DialogCancel);
    }

    fn confirm_replace(&mut self) {
        let Some(player) = self.player.as_ref() else {
            return;
        };
        let name = player.clip.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.overlay = Some(Overlay::Dialog(Dialog {
            title: "Replace the original clip?".to_string(),
            emphasis: name,
            body: "The parts outside the selection are removed for good.".to_string(),
            confirm: Some("Replace".to_string()),
            action: DialogAction::ReplaceWithTrim,
        }));
        self.input.focus = Some(Id::DialogCancel);
    }

    fn start_trim(&mut self, replace: bool) {
        if self.trim_job.is_some() {
            return;
        }
        let Some(player) = self.player.as_mut() else {
            return;
        };
        let Some(trim) = player.trim else {
            return;
        };
        if replace {
            player.video = None;
            player.bounds = None;
            self.backend.release(&player.clip.path);
        }
        match TrimJob::start(player.clip.path.clone(), replace, trim.start, trim.end) {
            Ok(job) => {
                self.trim_job = Some(job);
                self.one_shot(TRIM_TIMER, TRIM_POLL_MS);
            }
            Err(e) => {
                let source = player.clip.path.clone();
                self.reopen_player(&source);
                self.error_dialog("Could not trim the clip", &anyhow::Error::new(e));
            }
        }
    }

    pub fn poll_trim(&mut self) {
        let Some(job) = self.trim_job.as_ref() else {
            self.stop_timer(TRIM_TIMER);
            return;
        };
        let Poll::Finished(result) = job.poll() else {
            return;
        };
        self.stop_timer(TRIM_TIMER);
        let Some(job) = self.trim_job.take() else {
            return;
        };
        self.gfx.forget_thumbnail(&job.dest);
        self.refresh_clips();
        let showing_source = self.player.as_ref().is_some_and(|p| p.clip.path == job.source);
        match result {
            Ok(()) if job.replace => {
                if showing_source {
                    self.reopen_player(&job.dest);
                }
                self.show_snack("Clip trimmed");
            }
            Ok(()) => {
                if showing_source && let Some(player) = self.player.as_mut() {
                    player.trim = None;
                }
                let name = job.dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.show_snack(&format!("Saved as {name}"));
            }
            Err(message) => {
                if showing_source && job.replace {
                    self.reopen_player(&job.source);
                }
                self.error_dialog("Could not trim the clip", &anyhow::anyhow!(message));
            }
        }
        self.invalidate();
    }

    fn reopen_player(&mut self, path: &Path) {
        match self.clips.items.iter().position(|c| c.path == path) {
            Some(index) => self.open_player(index),
            None => self.close_player(),
        }
    }

    pub fn error_dialog(&mut self, title: &str, error: &anyhow::Error) {
        self.overlay = Some(Overlay::Dialog(Dialog {
            title: title.to_string(),
            emphasis: String::new(),
            body: format!("{error:#}"),
            confirm: None,
            action: DialogAction::Dismiss,
        }));
        self.input.focus = Some(Id::DialogCancel);
    }

    fn run_dialog(&mut self) {
        let Some(Overlay::Dialog(dialog)) = self.overlay.take() else {
            return;
        };
        self.close_overlay();
        match dialog.action {
            DialogAction::Delete(path) => self.delete_clip(&path),
            DialogAction::ForgetUpload(path) => {
                self.backend.forget_upload(&path);
                self.refresh_clips();
                self.show_snack("Removed from the list");
            }
            DialogAction::ReplaceWithTrim => self.start_trim(true),
            DialogAction::Dismiss => {}
        }
    }

    fn delete_clip(&mut self, path: &Path) {
        match self.backend.delete(path) {
            Ok(()) => {
                self.gfx.forget_thumbnail(path);
                self.refresh_clips();
                if self.player.as_ref().is_some_and(|p| p.clip.path == path) {
                    self.close_player();
                }
                self.show_snack("Moved to the Recycle Bin");
            }
            Err(e) => self.error_dialog("Could not delete the clip", &e),
        }
    }

    pub fn show_snack(&mut self, text: &str) {
        self.snack = Some((text.to_string(), true));
        self.one_shot(SNACK_TIMER, SNACK_MS);
        self.invalidate();
    }

    pub fn change_config(&mut self, next: Config, field: Option<Field>) {
        if next == self.config {
            return;
        }
        self.config = next.clone();
        if let Some(changed) = field.filter(|f| needs_restart(*f)) {
            self.settings.note = Some(changed);
            self.one_shot(NOTE_TIMER, NOTE_MS);
        }
        self.emit(UiCommand::SettingsChanged(Box::new(next)));
        self.invalidate();
    }

    pub fn folder_picked(&mut self, result: Result<Option<PathBuf>>) {
        match result {
            Ok(Some(path)) => {
                let next = apply_clips_dir(&self.config, &path.display().to_string());
                self.change_config(next, None);
            }
            Ok(None) => {}
            Err(e) => self.error_dialog("Could not open the folder picker", &e),
        }
    }

    pub fn refresh_clips(&mut self) {
        if matches!(self.overlay, Some(Overlay::Menu(_))) {
            self.close_overlay();
        }
        let items = self.backend.list();
        self.clips.set_items(items);
        self.invalidate();
    }

    pub fn levels_updated(&mut self) {
        self.load_levels();
        self.invalidate();
    }

    fn load_levels(&mut self) {
        let Some(player) = self.player.as_mut() else {
            return;
        };
        if player.levels.is_some() {
            return;
        }
        if let Some(levels) = self.backend.levels(&player.clip.path) {
            player.levels = Some(levels);
        }
    }

    pub fn thumbnails_updated(&mut self) {
        self.gfx.forget_missing_thumbnails();
        self.invalidate();
    }

    pub fn set_status(&mut self, status: StatusModel) {
        if status != self.status {
            self.status = status;
            self.invalidate();
        }
    }

    pub fn set_config(&mut self, config: Config) {
        if config != self.config {
            self.config = config;
            self.invalidate();
        }
    }
}
