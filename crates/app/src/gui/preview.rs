use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};

use super::fake_sources::FakeSources;
use super::model::{ClipItem, ClipsBackend, LinkState, RecorderState, StatusModel, Thumb, Upload, VideoFactory, VideoSurface};
use super::state::WindowParams;
use super::ui::Page;
use super::window::MainWindow;
use crate::config::{Capture, Config};
use crate::share::{ShareStage, now_secs};

const PREVIEW_SECONDS: u64 = 240;

struct NoClips;

fn preview_clips() -> Vec<ClipItem> {
    let now = SystemTime::now();
    let uploads = [None, Some((true, 30 * 86_400)), Some((false, 12 * 86_400)), Some((false, 9 * 3600)), Some((false, 86_400))];
    (0u64..)
        .zip(uploads)
        .map(|(n, upload)| ClipItem {
            path: PathBuf::from(format!("{n}.mp4")),
            title: format!("Hindsight 2026-12-{} 20-58-24 (5m)", 28 - n),
            created: now - Duration::from_secs(n * 86_400),
            bytes: 80_000_000 * (n + 1),
            duration_ms: if n == 3 { 0 } else { 61_000 * (n + 1) },
            upload: upload.map(|(local, left)| Upload { expires_at: now_secs() + left + 60, local }),
        })
        .collect()
}

impl ClipsBackend for NoClips {
    fn list(&self) -> Vec<ClipItem> {
        if env("HINDSIGHT_PREVIEW_CLIPS") == "1" { preview_clips() } else { Vec::new() }
    }

    fn thumbnail(&self, _: &Path) -> Option<Thumb> {
        None
    }

    fn delete(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn reveal(&self, _: &Path) {}

    fn levels(&self, _: &Path) -> Option<std::sync::Arc<hindsight_core::library::LevelMap>> {
        None
    }
}

struct NoVideo;

impl VideoFactory for NoVideo {
    fn open(&self, _: HWND, _: &Path) -> anyhow::Result<Box<dyn VideoSurface>> {
        anyhow::bail!("the preview has no video")
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn preview_config() -> Config {
    let capture = match env("HINDSIGHT_PREVIEW_SOURCE").as_str() {
        "missing" => Capture::window("r5apex.exe", "Apex Legends"),
        "app" => Capture::window("valorant.exe", "VALORANT"),
        _ => Capture::primary(),
    };
    let autosave_on_close = env("HINDSIGHT_PREVIEW_AUTOSAVE") != "off";
    Config { capture: Capture { autosave_on_close, ..capture }, ..Config::default() }
}

fn preview_status() -> StatusModel {
    let (state, target) = match env("HINDSIGHT_PREVIEW_STATE").as_str() {
        "waiting" | "autosaved" => (RecorderState::Waiting, "Apex Legends"),
        _ => (RecorderState::Recording, "Primary screen"),
    };
    let autosaved = (env("HINDSIGHT_PREVIEW_STATE") == "autosaved").then_some(300);
    StatusModel {
        state,
        target: target.to_string(),
        summary: "1080p60 \u{00B7} NVENC \u{00B7} last 15 min".to_string(),
        shortcut: "Ctrl+Shift+F9".to_string(),
        stream_deck: LinkState::Waiting,
        autosaved,
    }
}

#[test]
#[ignore]
fn preview_window() {
    unsafe {
        std::env::set_var("HINDSIGHT_TEST_NOACTIVATE", "1");
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let params = WindowParams {
        clips: Rc::new(NoClips),
        sources: Rc::new(FakeSources),
        video: Box::new(NoVideo),
        config: preview_config(),
        default_clips_dir: PathBuf::from("C:\\Users\\Player\\Videos\\Hindsight"),
        status: preview_status(),
        on_command: Box::new(|command| eprintln!("preview command: {command:?}")),
    };
    let window = MainWindow::open(params).expect("opening the preview window");
    if env("HINDSIGHT_PREVIEW_PAGE") == "settings" {
        window.show_page(Page::Settings);
    }
    if let Ok(percent) = env("HINDSIGHT_PREVIEW_UPLOAD").parse() {
        window.share_stage(Path::new("clip.mp4"), ShareStage::Sending(percent));
    }
    if let Ok(percent) = env("HINDSIGHT_PREVIEW_DOWNLOAD").parse() {
        window.fetch_progress(Path::new("4.mp4"), percent);
    }
    eprintln!("preview pid {}", std::process::id());
    let deadline = Instant::now() + Duration::from_secs(PREVIEW_SECONDS);
    let mut msg = MSG::default();
    while window.is_open() && Instant::now() < deadline {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
