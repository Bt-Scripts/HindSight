use anyhow::{Context, Result};
use hindsight_core::control::{self, ControlHandler, SaveFailure, SaveOutcome, ServerConfig, ServerHandle};
use hindsight_core::encode::EncoderPreference;
use hindsight_core::library::ShareCopies;
use hindsight_core::recorder::{Recorder, RecorderConfig, RecorderError, RecorderState, RecorderStatus};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use windows::Win32::Foundation::HWND;

use crate::bridge::RecorderBridge;
use crate::config::{Config, EncoderChoice};
use crate::gui::{MainWindow, UiCommand};
use crate::notice::{self, Notice, SaveReason};
use crate::paths::AppPaths;
use crate::share::{ShareError, ShareStage, Shared, Sharer};
use crate::ui::tray::{MenuEntry, Tray, TrayState};
use crate::ui::{self, UiEvent, UiNotifier, theme};
use crate::{autostart, hotkey, shell};

mod autosave;
mod fetching;
mod saving;
mod sharing;
mod window_link;

pub use sharing::ShareOrigin;

const CMD_SAVE: u32 = 100;
const CMD_OPEN_WINDOW: u32 = 101;
const CMD_PAUSE: u32 = 102;
const STATUS_INTERVAL_MS: u32 = 1000;
const CMD_QUIT: u32 = 199;
const PORT_ATTEMPTS: u16 = 10;
const OPEN_WINDOW_ENV: &str = "HINDSIGHT_OPEN_WINDOW";

pub enum AppEvent {
    SaveFinished {
        requested: u32,
        reason: SaveReason,
        result: Result<SaveOutcome, SaveFailure>,
    },
    RecorderStarted(Result<Recorder, RecorderError>),
    ResumeFinished(Result<(), RecorderError>),
    Window(UiCommand),
    ClipsChanged,
    ThumbnailsReady,
    LevelsReady,
    Shared {
        clip: Option<PathBuf>,
        origin: ShareOrigin,
        result: Result<Shared, ShareError>,
    },
    ShareStage {
        clip: PathBuf,
        stage: ShareStage,
    },
    CopyReady {
        clip: PathBuf,
        result: Result<PathBuf, String>,
    },
    FetchProgress {
        clip: PathBuf,
        percent: u8,
    },
    Fetched {
        clip: PathBuf,
        result: Result<(), String>,
    },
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
    sharer: Arc<Sharer>,
    copies: Arc<ShareCopies>,
    copying: Option<PathBuf>,
    uploads: HashMap<PathBuf, ShareStage>,
    downloads: HashMap<PathBuf, u8>,
    notifier: UiNotifier<AppEvent>,
    events: Receiver<AppEvent>,
    server: Option<ServerHandle>,
    recorder: Option<Recorder>,
    hotkey_active: bool,
    saving: bool,
    pending_save: Option<saving::PendingSave>,
    autosave: autosave::AutosaveWatch,
    click: ClickAction,
    window: Option<MainWindow>,
    library: Option<std::rc::Rc<crate::library_link::ClipLibrary>>,
    window_closed_once: bool,
}

impl App {
    pub fn new(paths: AppPaths, config: Config, hwnd: HWND, warnings: &[String]) -> Result<Self> {
        let (sender, events) = mpsc::channel();
        let notifier = UiNotifier::new(hwnd, sender);
        let copies = Arc::new(ShareCopies::new(paths.share_dir.clone()));
        sharing::prune_copies(&copies);
        fetching::clear_leftovers(paths.clips_dir(&config.general.clips_dir));
        let sharer = Arc::new(Sharer::new(
            config.share.clone(),
            paths.clips_dir(&config.general.clips_dir),
            paths.links_file.clone(),
            Arc::clone(&copies),
        ));
        let report = notifier.clone();
        let stages = notifier.clone();
        let bridge = RecorderBridge::new(
            config.buffer.minutes,
            Arc::clone(&sharer),
            Box::new(move |clip, result| report.send(AppEvent::Shared { clip, origin: ShareOrigin::StreamDeck, result })),
            Box::new(move |clip, stage| stages.send(AppEvent::ShareStage { clip: clip.to_path_buf(), stage })),
        );
        let mut app = Self {
            tray: Tray::new(hwnd)?,
            bridge: Arc::new(bridge),
            sharer,
            copies,
            copying: None,
            uploads: HashMap::new(),
            downloads: HashMap::new(),
            notifier,
            events,
            paths,
            config,
            hwnd,
            server: None,
            recorder: None,
            hotkey_active: false,
            saving: false,
            pending_save: None,
            autosave: autosave::AutosaveWatch::default(),
            click: ClickAction::None,
            window: None,
            library: None,
            window_closed_once: false,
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
        if std::env::var(OPEN_WINDOW_ENV).is_ok_and(|v| v == "1") {
            app.open_window();
        }
        Ok(app)
    }

    fn recorder_config(&self) -> RecorderConfig {
        let video = &self.config.video;
        let encoder = match video.encoder {
            EncoderChoice::Auto => EncoderPreference::Auto,
            EncoderChoice::Nvenc => EncoderPreference::Nvenc,
            EncoderChoice::Hardware => EncoderPreference::Hardware,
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
            push_to_talk: self.config.audio.push_to_talk_code(),
            buffer_minutes: self.config.buffer.minutes,
            target: capture_target(&self.config.capture),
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
                self.bridge.attach(recorder.handle(), self.clips_dir());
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
        let status = self.recorder.as_ref().map(Recorder::status);
        self.watch_autosave(status.as_ref());
        let (state, line) = match &status {
            Some(status) => (tray_state(status), notice::recorder_line(status, self.config.video.height)),
            None => (TrayState::Idle, "Starting recorder".to_string()),
        };
        log_failure("updating tray", self.tray.set_state(state, &format!("Hindsight \u{00B7} {line}")));
        self.push_window_status();
    }

    fn clips_dir(&self) -> PathBuf {
        self.paths.clips_dir(&self.config.general.clips_dir)
    }

    fn restart_recorder(&mut self) {
        self.autosave = self.autosave.suppressed(None);
        self.bridge.detach();
        if let Some(recorder) = self.recorder.take() {
            recorder.stop();
        }
        self.start_recorder();
        self.refresh_status();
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
            UiEvent::TrayOpen => self.open_window(),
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
            UiEvent::Hotkey(id) if id == hotkey::SAVE_HOTKEY_ID => self.save_manual(),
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

    fn sync_autostart(&mut self) {
        if let Err(e) = autostart::set_enabled(self.config.general.start_with_windows) {
            tracing::warn!("syncing start with Windows: {e:#}");
            self.notify(
                Notice { title: "Could not change start with Windows".into(), body: format!("{e:#}") },
                ClickAction::None,
            );
        }
    }

    fn menu_entries(&self) -> Vec<MenuEntry> {
        let save_label = if self.hotkey_active {
            format!("Save last {}\t{}", notice::duration_words(self.config.hotkey.seconds), self.config.hotkey.keys)
        } else {
            format!("Save last {}", notice::duration_words(self.config.hotkey.seconds))
        };
        vec![
            item(CMD_OPEN_WINDOW, "Open Hindsight", false, true, true),
            item(CMD_SAVE, &save_label, false, !self.saving, false),
            item(CMD_PAUSE, "Pause recording", self.is_paused(), self.recorder.is_some(), false),
            MenuEntry::Separator,
            MenuEntry::action(CMD_QUIT, "Quit Hindsight"),
        ]
    }

    fn run_command(&mut self, command: u32) {
        match command {
            CMD_OPEN_WINDOW => self.open_window(),
            CMD_SAVE => self.save_manual(),
            CMD_PAUSE => self.toggle_pause(),
            CMD_QUIT => {
                self.autosave = self.autosave.stopped();
                self.window = None;
                ui::quit(self.hwnd);
            }
            _ => {}
        }
    }

    fn save_manual(&mut self) {
        self.request_save(self.config.hotkey.seconds, SaveReason::Manual);
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                AppEvent::SaveFinished { requested, reason, result } => self.save_finished(requested, reason, result),
                AppEvent::RecorderStarted(result) => self.recorder_started(result),
                AppEvent::ResumeFinished(Err(e)) => {
                    tracing::warn!("resume failed: {e}");
                    self.notify(Notice { title: "Could not resume recording".into(), body: e.to_string() }, ClickAction::None);
                }
                AppEvent::ResumeFinished(Ok(())) => self.refresh_status(),
                AppEvent::Window(command) => self.handle_command(command),
                AppEvent::ClipsChanged => self.clips_changed(),
                AppEvent::ThumbnailsReady => self.thumbnails_ready(),
                AppEvent::LevelsReady => self.levels_ready(),
                AppEvent::Shared { clip, origin, result } => self.share_finished(clip, origin, result),
                AppEvent::ShareStage { clip, stage } => self.share_stage(&clip, stage),
                AppEvent::CopyReady { clip, result } => self.copy_ready(clip, result),
                AppEvent::FetchProgress { clip, percent } => self.fetch_progress(&clip, percent),
                AppEvent::Fetched { clip, result } => self.fetch_finished(clip, result),
            }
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
        let dir = self.clips_dir();
        let result = std::fs::create_dir_all(&dir)
            .with_context(|| format!("creating {}", dir.display()))
            .and_then(|()| shell::open_path(&dir));
        log_failure("opening clips folder", result);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.autosave = self.autosave.stopped();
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

fn tray_state(status: &RecorderStatus) -> TrayState {
    match status.state {
        RecorderState::Recording => TrayState::Recording,
        RecorderState::Paused => TrayState::Paused,
        RecorderState::Error(_) => TrayState::Error,
        RecorderState::Starting | RecorderState::Restarting => TrayState::Idle,
    }
}

fn item(id: u32, label: &str, checked: bool, enabled: bool, default: bool) -> MenuEntry {
    MenuEntry::Item { id, label: label.to_string(), checked, enabled, default }
}

fn capture_target(capture: &crate::config::Capture) -> hindsight_core::capture::CaptureTarget {
    use crate::config::CaptureSource;
    use hindsight_core::capture::CaptureTarget;
    match capture.source {
        CaptureSource::Primary => CaptureTarget::PrimaryMonitor,
        CaptureSource::Monitor => CaptureTarget::Monitor { device: capture.monitor.clone() },
        CaptureSource::Window => CaptureTarget::Window {
            exe: capture.window_exe.clone(),
            title: capture.window_title.clone(),
        },
    }
}

fn log_failure(what: &str, result: Result<()>) {
    if let Err(e) = result {
        tracing::warn!("{what}: {e:#}");
    }
}
