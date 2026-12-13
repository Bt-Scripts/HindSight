use anyhow::{Context, Result, bail};
use hindsight_core::control::{self, ServerConfig, ServerHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use crate::bridge::RecorderBridge;
use crate::clipboard;
use crate::config::Config;
use crate::paths::AppPaths;
use crate::ui::tray::{MenuEntry, Tray};
use crate::ui::{self, UiEvent, theme};

const CMD_OPEN_CLIPS: u32 = 100;
const CMD_OPEN_SETTINGS: u32 = 101;
const CMD_OPEN_LOGS: u32 = 102;
const CMD_COPY_TOKEN: u32 = 103;
const PORT_ATTEMPTS: u16 = 10;
const CMD_QUIT: u32 = 199;

pub struct App {
    paths: AppPaths,
    config: Config,
    hwnd: HWND,
    tray: Tray,
    server: Option<ServerHandle>,
}

impl App {
    pub fn new(paths: AppPaths, config: Config, hwnd: HWND, warnings: &[String]) -> Result<Self> {
        let tray = Tray::new(hwnd)?;
        let mut app = Self {
            paths,
            config,
            hwnd,
            tray,
            server: None,
        };
        if let Some(first) = warnings.first() {
            app.tray.notify("Check your settings", first);
        }
        if app.config.server.enabled {
            app.start_server();
        }
        Ok(app)
    }

    fn start_server(&mut self) {
        let config = ServerConfig {
            port: self.config.server.port,
            port_attempts: PORT_ATTEMPTS,
            token: self.config.server.token.clone(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        };
        let bridge = Arc::new(RecorderBridge::new(self.config.buffer.minutes));
        match control::start(config, bridge) {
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
                self.tray.notify("Stream Deck link unavailable", &e.to_string());
            }
        }
    }

    fn link_label(&self) -> String {
        match &self.server {
            Some(server) => format!("Stream Deck link on port {}", server.port()),
            None => "Stream Deck link off".to_string(),
        }
    }

    fn copy_token(&self) {
        match clipboard::set_text(self.hwnd, &self.config.server.token) {
            Ok(()) => self.tray.notify("Token copied", "Paste it into the Hindsight Stream Deck key settings if pairing is not automatic."),
            Err(e) => tracing::warn!("copying token: {e:#}"),
        }
    }

    pub fn handle(&mut self, event: UiEvent) {
        match event {
            UiEvent::TrayMenu { x, y } => {
                let entries = self.menu_entries();
                if let Some(command) = self.tray.show_menu(x, y, &entries) {
                    self.run_command(command);
                }
            }
            UiEvent::BalloonClicked => self.open_clips(),
            UiEvent::TaskbarCreated => log_failure("re-adding tray icon", self.tray.add()),
            UiEvent::ThemeChanged => {
                theme::apply_menu_theme();
                log_failure("refreshing tray icon", self.tray.refresh_icons());
            }
            UiEvent::AnotherInstance => self
                .tray
                .notify("Hindsight is already running", "Find it in the system tray."),
        }
    }

    fn menu_entries(&self) -> Vec<MenuEntry> {
        let version = env!("CARGO_PKG_VERSION");
        vec![
            MenuEntry::Label(format!("Hindsight {version}")),
            MenuEntry::Label("Recorder not running".to_string()),
            MenuEntry::Label(self.link_label()),
            MenuEntry::Separator,
            MenuEntry::Item {
                id: CMD_OPEN_CLIPS,
                label: "Open clips folder".to_string(),
                checked: false,
                enabled: true,
                default: true,
            },
            MenuEntry::action(CMD_OPEN_SETTINGS, "Settings file"),
            MenuEntry::Item {
                id: CMD_COPY_TOKEN,
                label: "Copy Stream Deck token".to_string(),
                checked: false,
                enabled: self.server.is_some(),
                default: false,
            },
            MenuEntry::action(CMD_OPEN_LOGS, "Logs"),
            MenuEntry::Separator,
            MenuEntry::action(CMD_QUIT, "Quit Hindsight"),
        ]
    }

    fn run_command(&mut self, command: u32) {
        match command {
            CMD_OPEN_CLIPS => self.open_clips(),
            CMD_OPEN_SETTINGS => log_failure("opening settings", open_in_editor(&self.paths.config_file)),
            CMD_OPEN_LOGS => log_failure("opening logs", open_path(&self.paths.logs_dir)),
            CMD_COPY_TOKEN => self.copy_token(),
            CMD_QUIT => ui::quit(self.hwnd),
            _ => {}
        }
    }

    fn clips_dir(&self) -> PathBuf {
        self.paths.clips_dir(&self.config.general.clips_dir)
    }

    fn open_clips(&self) {
        let dir = self.clips_dir();
        let result = std::fs::create_dir_all(&dir)
            .with_context(|| format!("creating {}", dir.display()))
            .and_then(|()| open_path(&dir));
        log_failure("opening clips folder", result);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            server.stop();
            control::remove_connection_file(&self.paths.connection_file);
        }
    }
}

fn log_failure(what: &str, result: Result<()>) {
    if let Err(e) = result {
        tracing::warn!("{what}: {e:#}");
    }
}

fn shell_open(file: &HSTRING, params: PCWSTR) -> bool {
    let result = unsafe { ShellExecuteW(None, w!("open"), file, params, PCWSTR::null(), SW_SHOWNORMAL) };
    result.0 as isize > 32
}

fn open_path(path: &Path) -> Result<()> {
    if shell_open(&HSTRING::from(path), PCWSTR::null()) {
        Ok(())
    } else {
        bail!("shell could not open {}", path.display())
    }
}

fn open_in_editor(path: &Path) -> Result<()> {
    if open_path(path).is_ok() {
        return Ok(());
    }
    let quoted = HSTRING::from(format!("\"{}\"", path.display()));
    if shell_open(&HSTRING::from("notepad.exe"), PCWSTR(quoted.as_ptr())) {
        Ok(())
    } else {
        bail!("could not open {} in an editor", path.display())
    }
}
