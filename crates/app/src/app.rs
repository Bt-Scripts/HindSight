use anyhow::{Context, Result};
use hindsight_core::control::{self, ControlHandler, SaveFailure, SaveOutcome, ServerConfig, ServerHandle};
use hindsight_core::encode::EncoderPreference;
use hindsight_core::recorder::{Recorder, RecorderConfig, RecorderError, RecorderState};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use windows::Win32::Foundation::HWND;

use crate::bridge::RecorderBridge;
use crate::config::{self, Config, EncoderChoice, General};
use crate::notice::{self, Notice};
use crate::paths::AppPaths;
use crate::ui::tray::{MenuEntry, Tray, TrayState};
use crate::ui::{self, UiEvent, UiNotifier, theme};
use crate::{autostart, clipboard, hotkey, plugin_install, shell};

const CMD_SAVE: u32 = 100;
const CMD_OPEN_CLIPS: u32 = 101;
const CMD_OPEN_SETTINGS: u32 = 102;
const CMD_OPEN_LOGS: u32 = 103;
const CMD_COPY_TOKEN: u32 = 104;
const CMD_AUTOSTART: u32 = 105;
const CMD_INSTALL_PLUGIN: u32 = 106;
const CMD_PAUSE: u32 = 107;
const STATUS_INTERVAL_MS: u32 = 1000;
const CMD_QUIT: u32 = 199;
const PORT_ATTEMPTS: u16 = 10;

pub enum AppEvent {
    SaveFinished {
        requested: u32,
        result: Result<SaveOutcome, SaveFailure>,
    },
    RecorderStarted(Result<Recorder, RecorderError>),
    ResumeFinished(Result<(), RecorderError>),
}

enum ClickAction {
    None,
    OpenClips,
    Reveal(PathBuf),
}

pub struct App {
    paths: AppPaths,
    config: Config,
    hwnd: HWND,
    tray: Tray,
    bridge: Arc<RecorderBridge>,
    notifier: UiNotifier<AppEvent>,
    events: Receiver<AppEvent>,
    server: Option<ServerHandle>,
    recorder: Option<Recorder>,
    hotkey_active: bool,
    saving: bool,
    click: ClickAction,
}

impl App {
    pub fn new(paths: AppPaths, config: Config, hwnd: HWND, warnings: &[String]) -> Result<Self> {
        let (sender, events) = mpsc::channel();
        let mut app = Self {
            tray: Tray::new(hwnd)?,
            bridge: Arc::new(RecorderBridge::new(config.buffer.minutes)),
            notifier: UiNotifier::new(hwnd, sender),
            events,
            paths,
            config,
            hwnd,
            server: None,
            recorder: None,
            hotkey_active: false,
            saving: false,
            click: ClickAction::None,
        };
        if let Some(first) = warnings.first() {
            app.notify(Notice { title: "Check your settings".into(), body: first.clone() }, ClickAction::None);
        }
        if app.config.server.enabled {
            app.start_server();
        }
        app.register_hotkey();
        app.sync_autostart();
        app.start_recorder();
        ui::start_status_timer(hwnd, STATUS_INTERVAL_MS);
        Ok(app)
    }

    fn recorder_config(&self) -> RecorderConfig {
        let video = &self.config.video;
        let encoder = match video.encoder {
            EncoderChoice::Auto => EncoderPreference::Auto,
            EncoderChoice::Nvenc | EncoderChoice::Hardware => EncoderPreference::Hardware,
            EncoderChoice::Software => EncoderPreference::Software,
        };
        RecorderConfig {
            width: video.width,
            height: video.height,
            fps: video.fps,
            bitrate_kbps: video.bitrate_kbps,
            encoder,
            capture_cursor: video.capture_cursor,
            desktop_audio: self.config.audio.desktop,
            microphone: self.config.audio.microphone,
            audio_kbps: self.config.audio.bitrate_kbps,
            buffer_minutes: self.config.buffer.minutes,
            ..RecorderConfig::new(self.paths.buffer_dir.clone())
        }
    }

    fn start_recorder(&mut self) {
        let config = self.recorder_config();
        let notifier = self.notifier.clone();
        let spawned = std::thread::Builder::new()
            .name("recorder-start".into())
            .spawn(move || notifier.send(AppEvent::RecorderStarted(Recorder::start(config))));
        if let Err(e) = spawned {
            tracing::error!("starting recorder thread: {e}");
        }
    }

    fn recorder_started(&mut self, result: Result<Recorder, RecorderError>) {
        match result {
            Ok(recorder) => {
                tracing::info!("recorder started");
                let clips_dir = self.paths.clips_dir(&self.config.general.clips_dir);
                self.bridge.attach(recorder.handle(), clips_dir);
                self.recorder = Some(recorder);
            }
            Err(e) => {
                tracing::error!("recorder failed to start: {e}");
                self.notify(Notice { title: "Recording could not start".into(), body: e.to_string() }, ClickAction::None);
            }
        }
        self.refresh_status();
    }

    fn refresh_status(&mut self) {
        let (state, line) = match &self.recorder {
            Some(recorder) => {
                let status = recorder.status();
                let state = match status.state {
                    RecorderState::Recording => TrayState::Recording,
                    RecorderState::Paused => TrayState::Paused,
                    RecorderState::Error(_) => TrayState::Error,
                    RecorderState::Starting | RecorderState::Restarting => TrayState::Idle,
                };
                (state, notice::recorder_line(&status, self.config.video.height))
            }
            None => (TrayState::Idle, "Starting recorder".to_string()),
        };
        log_failure("updating tray", self.tray.set_state(state, &format!("Hindsight \u{00B7} {line}")));
    }

    fn status_line(&self) -> String {
        match &self.recorder {
            Some(recorder) => notice::recorder_line(&recorder.status(), self.config.video.height),
            None => "Starting recorder".to_string(),
        }
    }

    fn is_paused(&self) -> bool {
        self.recorder.as_ref().is_some_and(|r| r.status().state == RecorderState::Paused)
    }

    fn toggle_pause(&mut self) {
        let Some(recorder) = &self.recorder else {
            return;
        };
        if self.is_paused() {
            let handle = recorder.handle();
            let notifier = self.notifier.clone();
            let spawned = std::thread::Builder::new()
                .name("recorder-resume".into())
                .spawn(move || notifier.send(AppEvent::ResumeFinished(handle.resume())));
            if let Err(e) = spawned {
                tracing::error!("starting resume thread: {e}");
            }
        } else {
            recorder.pause();
        }
        self.refresh_status();
    }

    pub fn handle(&mut self, event: UiEvent) {
        match event {
            UiEvent::TrayMenu { x, y } => {
                let entries = self.menu_entries();
                if let Some(command) = self.tray.show_menu(x, y, &entries) {
                    self.run_command(command);
                }
            }
            UiEvent::BalloonClicked => self.balloon_clicked(),
            UiEvent::TaskbarCreated => log_failure("re-adding tray icon", self.tray.add()),
            UiEvent::ThemeChanged => {
                theme::apply_menu_theme();
                log_failure("refreshing tray icon", self.tray.refresh_icons());
            }
            UiEvent::AnotherInstance => self.notify(
                Notice { title: "Hindsight is already running".into(), body: "Find it in the system tray.".into() },
                ClickAction::None,
            ),
            UiEvent::Hotkey(id) if id == hotkey::SAVE_HOTKEY_ID => self.request_save(self.config.hotkey.seconds),
            UiEvent::Hotkey(_) => {}
            UiEvent::Wake => self.drain_events(),
            UiEvent::Tick => self.refresh_status(),
        }
    }

    fn start_server(&mut self) {
        let config = ServerConfig {
            port: self.config.server.port,
            port_attempts: PORT_ATTEMPTS,
            token: self.config.server.token.clone(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        };
        let handler: Arc<dyn ControlHandler> = self.bridge.clone();
        match control::start(config, handler) {
            Ok(handle) => {
                let port = handle.port();
                tracing::info!("control server listening on 127.0.0.1:{port}");
                if let Err(e) = control::write_connection_file(&self.paths.connection_file, port, &self.config.server.token) {
                    tracing::warn!("writing connection file: {e}");
                }
                self.server = Some(handle);
            }
            Err(e) => {
                tracing::error!("control server failed: {e}");
                self.notify(Notice { title: "Stream Deck link unavailable".into(), body: e.to_string() }, ClickAction::None);
            }
        }
    }

    fn register_hotkey(&mut self) {
        let keys = self.config.hotkey.keys.clone();
        let result = hotkey::parse(&keys).and_then(|shortcut| hotkey::register(self.hwnd, shortcut));
        match result {
            Ok(()) => {
                self.hotkey_active = true;
                tracing::info!("save shortcut {keys} registered");
            }
            Err(e) => {
                tracing::warn!("save shortcut {keys}: {e:#}");
                self.notify(Notice { title: format!("Shortcut {keys} unavailable"), body: format!("{e:#}") }, ClickAction::None);
            }
        }
    }

    fn sync_autostart(&self) {
        log_failure("syncing start with Windows", autostart::set_enabled(self.config.general.start_with_windows));
    }

    fn menu_entries(&self) -> Vec<MenuEntry> {
        let save_label = if self.hotkey_active {
            format!("Save last {}\t{}", notice::duration_words(self.config.hotkey.seconds), self.config.hotkey.keys)
        } else {
            format!("Save last {}", notice::duration_words(self.config.hotkey.seconds))
        };
        vec![
            MenuEntry::Label(format!("Hindsight {}", env!("CARGO_PKG_VERSION"))),
            MenuEntry::Label(self.status_line()),
            MenuEntry::Label(self.link_label()),
            MenuEntry::Separator,
            item(CMD_SAVE, &save_label, false, !self.saving, false),
            item(CMD_OPEN_CLIPS, "Open clips folder", false, true, true),
            item(CMD_PAUSE, "Pause recording", self.is_paused(), self.recorder.is_some(), false),
            MenuEntry::Separator,
            item(CMD_INSTALL_PLUGIN, "Install Stream Deck plugin", false, plugin_install::is_bundled(), false),
            item(CMD_COPY_TOKEN, "Copy Stream Deck token", false, self.server.is_some(), false),
            item(CMD_AUTOSTART, "Start with Windows", self.config.general.start_with_windows, true, false),
            MenuEntry::action(CMD_OPEN_SETTINGS, "Settings file"),
            MenuEntry::action(CMD_OPEN_LOGS, "Logs"),
            MenuEntry::Separator,
            MenuEntry::action(CMD_QUIT, "Quit Hindsight"),
        ]
    }

    fn link_label(&self) -> String {
        match &self.server {
            Some(server) => format!("Stream Deck link on port {}", server.port()),
            None => "Stream Deck link off".to_string(),
        }
    }

    fn run_command(&mut self, command: u32) {
        match command {
            CMD_SAVE => self.request_save(self.config.hotkey.seconds),
            CMD_OPEN_CLIPS => self.open_clips(),
            CMD_OPEN_SETTINGS => log_failure("opening settings", shell::open_in_editor(&self.paths.config_file)),
            CMD_OPEN_LOGS => log_failure("opening logs", shell::open_path(&self.paths.logs_dir)),
            CMD_COPY_TOKEN => self.copy_token(),
            CMD_AUTOSTART => self.toggle_autostart(),
            CMD_INSTALL_PLUGIN => self.install_plugin(),
            CMD_PAUSE => self.toggle_pause(),
            CMD_QUIT => ui::quit(self.hwnd),
            _ => {}
        }
    }

    fn request_save(&mut self, seconds: u32) {
        if self.saving {
            return;
        }
        let bridge = Arc::clone(&self.bridge);
        let notifier = self.notifier.clone();
        let spawned = std::thread::Builder::new()
            .name("save-request".into())
            .spawn(move || {
                let result = bridge.save_clip(seconds);
                notifier.send(AppEvent::SaveFinished { requested: seconds, result });
            });
        match spawned {
            Ok(_) => self.saving = true,
            Err(e) => tracing::error!("starting save: {e}"),
        }
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                AppEvent::SaveFinished { requested, result } => self.save_finished(requested, result),
                AppEvent::RecorderStarted(result) => self.recorder_started(result),
                AppEvent::ResumeFinished(Err(e)) => {
                    tracing::warn!("resume failed: {e}");
                    self.notify(Notice { title: "Could not resume recording".into(), body: e.to_string() }, ClickAction::None);
                }
                AppEvent::ResumeFinished(Ok(())) => self.refresh_status(),
            }
        }
    }

    fn save_finished(&mut self, requested: u32, result: Result<SaveOutcome, SaveFailure>) {
        self.saving = false;
        match result {
            Ok(outcome) => {
                tracing::info!("clip saved: {}", outcome.path.display());
                let bytes = std::fs::metadata(&outcome.path).ok().map(|m| m.len());
                let shown = notice::save_succeeded(&outcome, requested, bytes);
                self.notify(shown, ClickAction::Reveal(outcome.path));
            }
            Err(failure) => {
                tracing::warn!("save failed: {:?} {}", failure.code, failure.message);
                self.notify(notice::save_failed(&failure), ClickAction::OpenClips);
            }
        }
    }

    fn copy_token(&mut self) {
        match clipboard::set_text(self.hwnd, &self.config.server.token) {
            Ok(()) => self.notify(
                Notice {
                    title: "Token copied".into(),
                    body: "Paste it into the Hindsight key settings if pairing is not automatic.".into(),
                },
                ClickAction::None,
            ),
            Err(e) => tracing::warn!("copying token: {e:#}"),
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

    fn toggle_autostart(&mut self) {
        let enabled = !self.config.general.start_with_windows;
        let result = autostart::set_enabled(enabled).and_then(|()| {
            config::update_file(&self.paths.config_file, |c| Config {
                general: General { start_with_windows: enabled, ..c.general.clone() },
                ..c.clone()
            })
        });
        match result {
            Ok(_) => {
                self.config = Config {
                    general: General { start_with_windows: enabled, ..self.config.general.clone() },
                    ..self.config.clone()
                };
            }
            Err(e) => self.notify(
                Notice { title: "Could not change start with Windows".into(), body: format!("{e:#}") },
                ClickAction::None,
            ),
        }
    }

    fn notify(&mut self, shown: Notice, click: ClickAction) {
        self.tray.notify(&shown.title, &shown.body);
        self.click = click;
    }

    fn balloon_clicked(&self) {
        match &self.click {
            ClickAction::None => {}
            ClickAction::OpenClips => self.open_clips(),
            ClickAction::Reveal(path) => log_failure("showing clip", shell::reveal(path)),
        }
    }

    fn open_clips(&self) {
        let dir = self.paths.clips_dir(&self.config.general.clips_dir);
        let result = std::fs::create_dir_all(&dir)
            .with_context(|| format!("creating {}", dir.display()))
            .and_then(|()| shell::open_path(&dir));
        log_failure("opening clips folder", result);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if self.hotkey_active {
            hotkey::unregister(self.hwnd);
        }
        self.bridge.detach();
        if let Some(recorder) = self.recorder.take() {
            recorder.stop();
        }
        if let Some(server) = self.server.take() {
            server.stop();
            control::remove_connection_file(&self.paths.connection_file);
        }
    }
}

fn item(id: u32, label: &str, checked: bool, enabled: bool, default: bool) -> MenuEntry {
    MenuEntry::Item { id, label: label.to_string(), checked, enabled, default }
}

fn log_failure(what: &str, result: Result<()>) {
    if let Err(e) = result {
        tracing::warn!("{what}: {e:#}");
    }
}
