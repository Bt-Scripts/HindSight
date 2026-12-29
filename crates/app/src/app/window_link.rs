use std::rc::Rc;

use super::{App, AppEvent, ClickAction, log_failure};
use crate::config::{self, Capture, CaptureSource, Config, exe_stem};
use crate::gui::{LinkState, MainWindow, RecorderState, StatusModel, UiCommand, WindowParams};
use crate::library_link::{ClipLibrary, PlayerFactory};
use crate::notice::{self, Notice};
use crate::{clipboard, hotkey, plugin_install, shell};
use hindsight_core::recorder::RecorderState as CoreState;

impl App {
    pub(super) fn open_window(&mut self) {
        if let Some(window) = &self.window
            && window.is_open()
        {
            window.bring_to_front();
            return;
        }
        let library = match ClipLibrary::new(
            self.clips_dir(),
            &self.paths.thumbs_dir,
            &self.paths.levels_dir,
            std::sync::Arc::clone(&self.copies),
            std::sync::Arc::clone(&self.sharer),
            self.notifier.clone(),
        ) {
            Ok(library) => Rc::new(library),
            Err(e) => {
                tracing::error!("opening clip library: {e:#}");
                self.notify(Notice { title: "Clips could not load".into(), body: format!("{e:#}") }, ClickAction::None);
                return;
            }
        };
        let notifier = self.notifier.clone();
        let params = WindowParams {
            video: Box::new(PlayerFactory),
            clips: library.clone(),
            sources: Rc::new(crate::sources_link::SystemSources),
            config: self.config.clone(),
            default_clips_dir: self.paths.default_clips_dir.clone(),
            status: self.status_model(),
            on_command: Box::new(move |command| notifier.send(AppEvent::Window(command))),
        };
        match MainWindow::open(params) {
            Ok(window) => {
                for (clip, stage) in &self.uploads {
                    window.share_stage(clip, *stage);
                }
                for (clip, percent) in &self.downloads {
                    window.fetch_progress(clip, *percent);
                }
                self.window = Some(window);
                self.library = Some(library);
            }
            Err(e) => {
                tracing::error!("opening window: {e:#}");
                self.notify(Notice { title: "Hindsight could not open".into(), body: format!("{e:#}") }, ClickAction::None);
            }
        }
    }

    pub(super) fn status_model(&self) -> StatusModel {
        let (state, summary) = match &self.recorder {
            None => (RecorderState::Stopped, "Starting recorder".to_string()),
            Some(recorder) => {
                let status = recorder.status();
                let state = match &status.state {
                    CoreState::Recording => RecorderState::Recording,
                    CoreState::Paused => RecorderState::Paused,
                    CoreState::Error(_) => RecorderState::Error,
                    CoreState::Starting if status.waiting => RecorderState::Waiting,
                    CoreState::Starting | CoreState::Restarting => RecorderState::Stopped,
                };
                (state, notice::sidebar_summary(&status, self.config.video.height, self.config.buffer.minutes))
            }
        };
        StatusModel {
            state,
            target: self.live_target_label(),
            summary,
            shortcut: self.config.hotkey.keys.clone(),
            stream_deck: LinkState::from_flags(
                self.server.is_some(),
                self.server.as_ref().is_some_and(|s| s.client_count() > 0),
            ),
            autosaved: self.autosaved_seconds(),
        }
    }

    fn live_target_label(&self) -> String {
        self.recorder
            .as_ref()
            .map(|r| r.status().target_label)
            .filter(|label| !label.is_empty())
            .unwrap_or_else(|| target_label(&self.config.capture))
    }

    pub(super) fn push_window_status(&self) {
        if let Some(window) = &self.window {
            window.set_status(self.status_model());
        }
    }

    pub(super) fn clips_changed(&self) {
        if let Some(window) = &self.window {
            window.refresh_clips();
        }
    }

    pub(super) fn levels_ready(&self) {
        if let Some(window) = &self.window {
            window.levels_updated();
        }
    }

    pub(super) fn thumbnails_ready(&self) {
        if let Some(window) = &self.window {
            window.thumbnails_updated();
        }
    }

    pub(super) fn handle_command(&mut self, command: UiCommand) {
        match command {
            UiCommand::SaveClip => self.save_manual(),
            UiCommand::TogglePause => self.toggle_pause(),
            UiCommand::InstallPlugin => self.install_plugin(),
            UiCommand::CopyToken => self.copy_token(),
            UiCommand::OpenLogs => log_failure("opening logs", shell::open_path(&self.paths.logs_dir)),
            UiCommand::OpenClipsFolder => self.open_clips(),
            UiCommand::OpenSettingsFile => log_failure("opening settings", shell::open_in_editor(&self.paths.config_file)),
            UiCommand::SettingsChanged(next) => self.apply_settings(*next),
            UiCommand::ShareClip(path) => self.share_clip(path),
            UiCommand::CopyClip(path) => self.copy_clip(path),
            UiCommand::FetchClip(path) => self.fetch_clip(path),
            UiCommand::Closed => self.window_closed(),
        }
    }

    fn window_closed(&mut self) {
        self.window = None;
        self.library = None;
        if !self.window_closed_once {
            self.window_closed_once = true;
            self.notify(
                Notice {
                    title: "Still recording".into(),
                    body: "Hindsight is still recording. Open it again from the tray.".into(),
                },
                ClickAction::None,
            );
        }
    }

    fn apply_settings(&mut self, next: Config) {
        let (next, warnings) = next.sanitized();
        for warning in &warnings {
            tracing::warn!("{warning}");
        }
        if let Err(e) = config::save(&self.paths.config_file, &next) {
            tracing::warn!("saving settings: {e:#}");
            self.notify(Notice { title: "Settings were not saved".into(), body: format!("{e:#}") }, ClickAction::None);
            return;
        }
        let previous = std::mem::replace(&mut self.config, next);
        if previous.hotkey.keys != self.config.hotkey.keys {
            self.reregister_hotkey();
        }
        if previous.general.start_with_windows != self.config.general.start_with_windows {
            self.sync_autostart();
        }
        if previous.general.clips_dir != self.config.general.clips_dir {
            self.clips_dir_changed();
        }
        if previous.share != self.config.share {
            self.sharer.configure(self.config.share.clone());
        }
        self.apply_capture_change(capture_change(&previous, &self.config));
        if previous.audio.push_to_talk_code() != self.config.audio.push_to_talk_code()
            && let Some(recorder) = &self.recorder
        {
            recorder.set_push_to_talk(self.config.audio.push_to_talk_code());
        }
        if let Some(window) = &self.window {
            window.set_config(self.config.clone());
        }
        self.push_window_status();
    }

    fn apply_capture_change(&mut self, change: CaptureChange) {
        match change {
            CaptureChange::None => {}
            CaptureChange::TargetOnly => self.retarget_recorder(),
            CaptureChange::Restart => self.restart_recorder(),
        }
    }

    fn retarget_recorder(&mut self) {
        let Some(recorder) = &self.recorder else {
            self.restart_recorder();
            return;
        };
        let epoch = recorder.status().epoch;
        let target = super::capture_target(&self.config.capture);
        self.autosave = self.autosave.suppressed(Some(epoch));
        match recorder.retarget(target) {
            Ok(()) => tracing::info!("recording target switched, buffer kept"),
            Err(e) => {
                tracing::warn!("switching target failed, restarting the recorder: {e}");
                self.restart_recorder();
            }
        }
        self.refresh_status();
    }

    fn clips_dir_changed(&mut self) {
        let dir = self.clips_dir();
        self.sharer.set_clips_dir(dir.clone());
        if let Some(recorder) = &self.recorder {
            self.bridge.attach(recorder.handle(), dir.clone());
        }
        if let Some(library) = &self.library {
            library.set_dir(dir);
        }
        self.clips_changed();
    }

    fn reregister_hotkey(&mut self) {
        if self.hotkey_active {
            hotkey::unregister(self.hwnd);
            self.hotkey_active = false;
        }
        self.register_hotkey();
    }

    fn copy_token(&mut self) {
        if let Err(e) = clipboard::set_text(self.hwnd, &self.config.server.token) {
            tracing::warn!("copying token: {e:#}");
            self.notify(Notice { title: "Token not copied".into(), body: format!("{e:#}") }, ClickAction::None);
        }
    }

    fn install_plugin(&mut self) {
        match plugin_install::install() {
            Ok(path) => tracing::info!("opened Stream Deck plugin package {}", path.display()),
            Err(e) => self.notify(
                Notice { title: "Stream Deck plugin not installed".into(), body: format!("{e:#}") },
                ClickAction::None,
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureChange {
    None,
    TargetOnly,
    Restart,
}

fn capture_change(a: &Config, b: &Config) -> CaptureChange {
    let pipeline = a.video != b.video || !a.audio.same_pipeline(&b.audio) || a.buffer != b.buffer;
    match (pipeline, a.capture.same_target(&b.capture)) {
        (true, _) => CaptureChange::Restart,
        (false, false) => CaptureChange::TargetOnly,
        (false, true) => CaptureChange::None,
    }
}

pub(super) fn target_label(capture: &Capture) -> String {
    match capture.source {
        CaptureSource::Primary => "Primary screen".to_string(),
        CaptureSource::Monitor => capture.monitor.strip_prefix("\\\\.\\").unwrap_or(&capture.monitor).to_string(),
        CaptureSource::Window => capitalized(exe_stem(&capture.window_exe)),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_capture_settings_restart_the_recorder() {
        let base = Config::default();
        let mut hotkey_only = base.clone();
        hotkey_only.hotkey.seconds = 30;
        assert_eq!(capture_change(&base, &hotkey_only), CaptureChange::None);
        let mut fps = base.clone();
        fps.video.fps = 30;
        assert_eq!(capture_change(&base, &fps), CaptureChange::Restart);
        let mut mic = base.clone();
        mic.audio.microphone = true;
        assert_eq!(capture_change(&base, &mic), CaptureChange::Restart);
        let mut buffer = base.clone();
        buffer.buffer.minutes = 5;
        assert_eq!(capture_change(&base, &buffer), CaptureChange::Restart);
        let source = Config { capture: Capture::window("valorant.exe", "VALORANT"), ..base.clone() };
        assert_eq!(capture_change(&base, &source), CaptureChange::TargetOnly);
        let both = Config { video: fps.video.clone(), ..source };
        assert_eq!(capture_change(&base, &both), CaptureChange::Restart);
    }

    #[test]
    fn push_to_talk_changes_apply_without_a_restart() {
        let base = Config { audio: crate::config::Audio { microphone: true, ..Config::default().audio }, ..Config::default() };
        let mut ptt = base.clone();
        ptt.audio.push_to_talk = true;
        ptt.audio.push_to_talk_key = "Mouse4".into();
        assert_eq!(capture_change(&base, &ptt), CaptureChange::None);
        assert_eq!(base.audio.push_to_talk_code(), None);
        assert_eq!(ptt.audio.push_to_talk_code(), Some(0x05));
        let mut mic_off = ptt.clone();
        mic_off.audio.microphone = false;
        assert_eq!(mic_off.audio.push_to_talk_code(), None);
    }

    #[test]
    fn autosave_settings_do_not_restart_the_recorder() {
        let base = Config { capture: Capture::window("valorant.exe", "VALORANT"), ..Config::default() };
        let off = Config { capture: Capture { autosave_on_close: false, ..base.capture.clone() }, ..base.clone() };
        assert_eq!(capture_change(&base, &off), CaptureChange::None);
        let whole = Config { capture: Capture { autosave_seconds: 0, ..base.capture.clone() }, ..base.clone() };
        assert_eq!(capture_change(&base, &whole), CaptureChange::None);
    }

    #[test]
    fn target_label_follows_the_capture_source() {
        assert_eq!(target_label(&Capture::primary()), "Primary screen");
        assert_eq!(target_label(&Capture::monitor("\\\\.\\DISPLAY2")), "DISPLAY2");
        assert_eq!(target_label(&Capture::window("valorant.exe", "VALORANT")), "Valorant");
        assert_eq!(target_label(&Capture::window("RocketLeague.exe", "")), "RocketLeague");
    }
}
