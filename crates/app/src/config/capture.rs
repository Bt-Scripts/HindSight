use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CaptureSource {
    #[default]
    Primary,
    Monitor,
    Window,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Capture {
    pub source: CaptureSource,
    pub monitor: String,
    pub window_exe: String,
    pub window_title: String,
}

impl Capture {
    pub fn primary() -> Self {
        Self::default()
    }

    pub fn monitor(device: &str) -> Self {
        Self { source: CaptureSource::Monitor, monitor: device.to_string(), ..Self::default() }
    }

    pub fn window(exe: &str, title: &str) -> Self {
        Self {
            source: CaptureSource::Window,
            window_exe: exe.to_string(),
            window_title: title.to_string(),
            ..Self::default()
        }
    }

    pub fn sanitized(&self) -> (Self, Option<String>) {
        match self.source {
            CaptureSource::Monitor if self.monitor.trim().is_empty() => {
                (Self::primary(), Some("capture.monitor is empty, recording the primary screen".to_string()))
            }
            CaptureSource::Window if self.window_exe.trim().is_empty() => {
                (Self::primary(), Some("capture.window_exe is empty, recording the primary screen".to_string()))
            }
            _ => (self.clone(), None),
        }
    }
}

pub fn exe_stem(exe: &str) -> &str {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    match name.len().checked_sub(4) {
        Some(cut) if name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(".exe") => &name[..cut],
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn default_is_primary_with_empty_fields() {
        let capture = Capture::default();
        assert_eq!(capture.source, CaptureSource::Primary);
        assert!(capture.monitor.is_empty());
        assert!(capture.window_exe.is_empty());
        assert!(capture.window_title.is_empty());
    }

    #[test]
    fn empty_monitor_device_means_primary() {
        let capture = Capture { source: CaptureSource::Monitor, monitor: "  ".to_string(), ..Capture::default() };
        let (clean, warning) = capture.sanitized();
        assert_eq!(clean, Capture::primary());
        assert!(warning.is_some());
    }

    #[test]
    fn empty_window_exe_means_primary() {
        let (clean, warning) = Capture::window("", "Game").sanitized();
        assert_eq!(clean, Capture::primary());
        assert!(warning.is_some());
    }

    #[test]
    fn complete_choices_are_kept() {
        let monitor = Capture::monitor("\\\\.\\DISPLAY2");
        assert_eq!(monitor.sanitized(), (monitor.clone(), None));
        let window = Capture::window("game.exe", "Game");
        assert_eq!(window.sanitized(), (window.clone(), None));
        assert_eq!(Capture::primary().sanitized(), (Capture::primary(), None));
    }

    #[test]
    fn exe_stem_drops_folder_and_extension() {
        assert_eq!(exe_stem("valorant.exe"), "valorant");
        assert_eq!(exe_stem("C:\\Games\\RocketLeague.EXE"), "RocketLeague");
        assert_eq!(exe_stem("tool"), "tool");
        assert_eq!(exe_stem(".exe"), "");
    }

    #[test]
    fn capture_section_parses_lowercase_sources() {
        let text = "[capture]\nsource = \"window\"\nwindow_exe = \"game.exe\"\nwindow_title = \"Game\"\n";
        let config = Config::parse(text).expect("parse");
        assert_eq!(config.capture, Capture::window("game.exe", "Game"));
        let monitor = Config::parse("[capture]\nsource = \"monitor\"\nmonitor = \"DISPLAY2\"\n").expect("parse");
        assert_eq!(monitor.capture.source, CaptureSource::Monitor);
        assert!(Config::parse("[capture]\nsource = \"Window\"\n").is_err());
    }

    #[test]
    fn missing_capture_section_records_primary() {
        let config = Config::parse("[video]\nfps = 30\n").expect("parse");
        assert_eq!(config.capture, Capture::default());
        let text = Config::default().to_toml().expect("serialise");
        assert!(text.contains("[capture]"));
        assert!(text.contains("source = \"primary\""));
    }

    #[test]
    fn sanitize_falls_back_to_primary_for_empty_capture_fields() {
        let config = Config { capture: Capture::window(" ", "Game"), ..Config::default() };
        let (clean, warnings) = config.sanitized();
        assert_eq!(clean.capture, Capture::primary());
        assert_eq!(warnings.len(), 1);
    }
}
