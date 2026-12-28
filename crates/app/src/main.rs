#![windows_subsystem = "windows"]

mod app;
mod art;
mod autostart;
mod bridge;
mod clipboard;
mod config;
mod gui;
mod hotkey;
mod library_link;
mod logging;
mod notice;
mod paths;
mod plugin_install;
mod ptt_key;
mod share;
mod shell;
mod sources_link;
mod single_instance;
mod ui;

use anyhow::Result;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::{HSTRING, w};

fn main() {
    if let Err(error) = run() {
        tracing::error!("fatal: {error:#}");
        let text = HSTRING::from(format!("Hindsight could not start.\n\n{error:#}"));
        unsafe {
            MessageBoxW(None, &text, w!("Hindsight"), MB_OK | MB_ICONERROR);
        }
    }
}

fn run() -> Result<()> {
    let Some(_instance) = single_instance::acquire()? else {
        single_instance::signal_existing();
        return Ok(());
    };
    let paths = paths::AppPaths::resolve()?;
    paths.ensure()?;
    let _log_guard = logging::init(&paths.logs_dir)?;
    tracing::info!("Hindsight {} starting", env!("CARGO_PKG_VERSION"));
    let loaded = config::load_or_create(&paths.config_file)?;
    for warning in &loaded.warnings {
        tracing::warn!("{warning}");
    }
    ui::theme::apply_menu_theme();
    let hwnd = ui::create_main_window()?;
    let mut app = app::App::new(paths, loaded.config, hwnd, &loaded.warnings)?;
    ui::run_loop(|event| app.handle(event));
    tracing::info!("Hindsight exiting");
    Ok(())
}
