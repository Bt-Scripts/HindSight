mod display_names;
mod icon;
mod monitors;
mod process;
mod rules;
mod window_list;

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub use icon::ICON_SIZE;
pub use monitors::list_monitors;
pub use rules::{display_name, exe_matches};
pub use window_list::list_windows;

use super::source::{CaptureSource, MonitorHandle, WindowHandle};
use crate::gpu::primary_monitor;

const PRIMARY_FALLBACK_LABEL: &str = "Primary display";

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CaptureTarget {
    #[default]
    PrimaryMonitor,
    Monitor {
        device: String,
    },
    Window {
        exe: String,
        title: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    pub device: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub primary: bool,
    pub index: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconBitmap {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<[u8]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub exe: String,
    pub exe_path: PathBuf,
    pub pid: u32,
    pub width: u32,
    pub height: u32,
    pub icon: Option<IconBitmap>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolved {
    Monitor(MonitorHandle),
    Window(WindowHandle),
    NotFound,
}

impl Resolved {
    pub fn source(self) -> Option<CaptureSource> {
        match self {
            Resolved::Monitor(monitor) => Some(CaptureSource::Monitor(monitor)),
            Resolved::Window(window) => Some(CaptureSource::Window(window)),
            Resolved::NotFound => None,
        }
    }
}

pub fn resolve(target: &CaptureTarget) -> Resolved {
    let found = match target {
        CaptureTarget::PrimaryMonitor => Some(Resolved::Monitor(primary_handle())),
        CaptureTarget::Monitor { device } => monitors::find_monitor(device).map(Resolved::Monitor),
        CaptureTarget::Window { exe, title } => {
            window_list::find_window(exe, title).map(Resolved::Window)
        }
    };
    found.unwrap_or(Resolved::NotFound)
}

pub fn monitor_name(monitor: MonitorHandle) -> Option<String> {
    monitors::monitor_label(monitor)
}

pub fn target_label(target: &CaptureTarget) -> String {
    match target {
        CaptureTarget::PrimaryMonitor => {
            monitor_name(primary_handle()).unwrap_or_else(|| PRIMARY_FALLBACK_LABEL.into())
        }
        CaptureTarget::Monitor { device } => monitors::find_monitor(device)
            .and_then(monitor_name)
            .unwrap_or_else(|| device.clone()),
        CaptureTarget::Window { exe, title } => display_name(exe, title),
    }
}

fn primary_handle() -> MonitorHandle {
    MonitorHandle::from_hmonitor(primary_monitor())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_target_round_trips_through_json() {
        let targets = [
            CaptureTarget::PrimaryMonitor,
            CaptureTarget::Monitor {
                device: r"\\.\DISPLAY2".into(),
            },
            CaptureTarget::Window {
                exe: "VALORANT-Win64-Shipping.exe".into(),
                title: "VALORANT  ".into(),
            },
        ];
        for target in targets {
            let json = serde_json::to_string(&target).unwrap_or_default();
            let back: Option<CaptureTarget> = serde_json::from_str(&json).ok();
            assert_eq!(back, Some(target), "{json}");
        }
    }

    #[test]
    fn default_target_is_the_primary_monitor() {
        assert_eq!(CaptureTarget::default(), CaptureTarget::PrimaryMonitor);
    }

    #[test]
    fn missing_targets_resolve_to_not_found() {
        let window = CaptureTarget::Window {
            exe: "no-such-hindsight-test-app.exe".into(),
            title: String::new(),
        };
        assert_eq!(resolve(&window), Resolved::NotFound);
        let monitor = CaptureTarget::Monitor {
            device: r"\\.\DISPLAY_MISSING".into(),
        };
        assert_eq!(resolve(&monitor), Resolved::NotFound);
        assert!(resolve(&CaptureTarget::PrimaryMonitor).source().is_some());
    }

    #[test]
    fn monitors_are_listed_with_one_based_indices() {
        let monitors = list_monitors();
        let indices: Vec<u32> = monitors.iter().map(|m| m.index).collect();
        let expected: Vec<u32> = (1..=monitors.len() as u32).collect();
        assert_eq!(indices, expected);
        assert!(monitors.len() <= 1 || monitors.iter().filter(|m| m.primary).count() == 1);
    }
}
