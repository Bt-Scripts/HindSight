use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CaptureSource {
    #[default]
    Primary,
    Monitor,
    Window,
}

pub const AUTOSAVE_DEFAULT_SECONDS: u32 = 300;
const AUTOSAVE_MIN_SECONDS: u32 = 30;
const AUTOSAVE_MAX_SECONDS: u32 = 3600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capture {
    pub source: CaptureSource,
    pub monitor: String,
    pub window_exe: String,
    pub window_title: String,
    pub autosave_on_close: bool,
    pub autosave_seconds: u32,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            source: CaptureSource::Primary,
            monitor: String::new(),
            window_exe: String::new(),
            window_title: String::new(),
            autosave_on_close: true,
            autosave_seconds: AUTOSAVE_DEFAULT_SECONDS,
        }
    }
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

    pub fn is_app(&self) -> bool {
        self.source == CaptureSource::Window
    }

    pub fn same_target(&self, other: &Capture) -> bool {
        self.source == other.source
            && self.monitor == other.monitor
            && self.window_exe == other.window_exe
            && self.window_title == other.window_title
    }

    pub fn with_target(&self, target: &Capture) -> Self {
        Self {
            autosave_on_close: self.autosave_on_close,
            autosave_seconds: self.autosave_seconds,
            ..target.clone()
        }
    }

    pub fn autosave_armed(&self) -> bool {
        self.is_app() && self.autosave_on_close
    }

    pub fn autosave_clip_seconds(&self, buffer_minutes: u32) -> u32 {
        let whole = buffer_minutes.saturating_mul(60);
        match self.autosave_seconds {
            0 => whole,
            seconds => seconds.min(whole),
        }
    }

    pub fn sanitized(&self) -> (Self, Option<String>) {
        match self.source {
            CaptureSource::Monitor if self.monitor.trim().is_empty() => (
                self.with_target(&Self::primary()),
                Some("capture.monitor is empty, recording the primary screen".to_string()),
            ),
            CaptureSource::Window if self.window_exe.trim().is_empty() => (
                self.with_target(&Self::primary()),
                Some("capture.window_exe is empty, recording the primary screen".to_string()),
            ),
            _ => (self.clone(), None),
        }
    }

    pub fn sanitized_for(&self, buffer_minutes: u32) -> (Self, Vec<String>) {
        let (target, target_warning) = self.sanitized();
        let (autosave_seconds, seconds_warning) = sanitize_autosave_seconds(self.autosave_seconds, buffer_minutes);
        let warnings = target_warning.into_iter().chain(seconds_warning).collect();
        (Self { autosave_seconds, ..target }, warnings)
    }
}

pub fn sanitize_autosave_seconds(value: u32, buffer_minutes: u32) -> (u32, Option<String>) {
    if value == 0 {
        return (0, None);
    }
    let limit = AUTOSAVE_MAX_SECONDS.min(buffer_minutes.saturating_mul(60)).max(AUTOSAVE_MIN_SECONDS);
    let clamped = value.clamp(AUTOSAVE_MIN_SECONDS, limit);
    let warning =
        (clamped != value).then(|| format!("capture.autosave_seconds = {value} is out of range, using {clamped}"));
    (clamped, warning)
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
    fn autosave_defaults_to_on_and_five_minutes() {
        let capture = Capture::default();
        assert!(capture.autosave_on_close);
        assert_eq!(capture.autosave_seconds, 300);
        let config = Config::parse("[capture]\nsource = \"window\"\nwindow_exe = \"game.exe\"\n").expect("parse");
        assert!(config.capture.autosave_on_close);
        assert_eq!(config.capture.autosave_seconds, 300);
        let text = Config::default().to_toml().expect("serialise");
        assert!(text.contains("autosave_on_close = true"));
        assert!(text.contains("autosave_seconds = 300"));
    }

    #[test]
    fn autosave_fields_parse_from_the_capture_section() {
        let config = Config::parse("[capture]\nautosave_on_close = false\nautosave_seconds = 0\n").expect("parse");
        assert!(!config.capture.autosave_on_close);
        assert_eq!(config.capture.autosave_seconds, 0);
    }

    #[test]
    fn autosave_seconds_are_clamped_unless_whole_buffer() {
        assert_eq!(sanitize_autosave_seconds(0, 15), (0, None));
        assert_eq!(sanitize_autosave_seconds(300, 15), (300, None));
        assert_eq!(sanitize_autosave_seconds(10, 15).0, 30);
        assert!(sanitize_autosave_seconds(10, 15).1.is_some());
        assert_eq!(sanitize_autosave_seconds(9999, 60).0, 3600);
        assert_eq!(sanitize_autosave_seconds(900, 5).0, 300);
        assert_eq!(sanitize_autosave_seconds(600, 1).0, 60);
    }

    #[test]
    fn config_sanitize_caps_autosave_at_the_buffer() {
        let mut config = Config::default();
        config.buffer.minutes = 5;
        config.capture.autosave_seconds = 900;
        let (clean, warnings) = config.sanitized();
        assert_eq!(clean.capture.autosave_seconds, 300);
        assert_eq!(warnings.len(), 1);
        config.capture.autosave_seconds = 0;
        let (whole, warnings) = config.sanitized();
        assert_eq!(whole.capture.autosave_seconds, 0);
        assert!(warnings.is_empty());
    }

    #[test]
    fn whole_buffer_means_buffer_length() {
        let capture = Capture { autosave_seconds: 0, ..Capture::window("game.exe", "Game") };
        assert_eq!(capture.autosave_clip_seconds(15), 900);
        let five = Capture::window("game.exe", "Game");
        assert_eq!(five.autosave_clip_seconds(15), 300);
        assert_eq!(five.autosave_clip_seconds(2), 120);
    }

    #[test]
    fn autosave_is_armed_only_for_applications() {
        assert!(Capture::window("game.exe", "Game").autosave_armed());
        assert!(!Capture::primary().autosave_armed());
        assert!(!Capture::monitor("\\\\.\\DISPLAY2").autosave_armed());
        let off = Capture { autosave_on_close: false, ..Capture::window("game.exe", "Game") };
        assert!(!off.autosave_armed());
    }

    #[test]
    fn target_comparison_ignores_autosave_fields() {
        let base = Capture::window("game.exe", "Game");
        let changed = Capture { autosave_on_close: false, autosave_seconds: 60, ..base.clone() };
        assert!(base.same_target(&changed));
        assert!(!base.same_target(&Capture::primary()));
        let picked = changed.with_target(&Capture::monitor("\\\\.\\DISPLAY2"));
        assert_eq!(picked.source, CaptureSource::Monitor);
        assert!(!picked.autosave_on_close);
        assert_eq!(picked.autosave_seconds, 60);
    }

    #[test]
    fn empty_target_fallback_keeps_autosave_choices() {
        let capture = Capture { autosave_on_close: false, ..Capture::window(" ", "Game") };
        let (clean, warning) = capture.sanitized();
        assert_eq!(clean.source, CaptureSource::Primary);
        assert!(!clean.autosave_on_close);
        assert!(warning.is_some());
    }

    #[test]
    fn sanitize_falls_back_to_primary_for_empty_capture_fields() {
        let config = Config { capture: Capture::window(" ", "Game"), ..Config::default() };
        let (clean, warnings) = config.sanitized();
        assert_eq!(clean.capture, Capture::primary());
        assert_eq!(warnings.len(), 1);
    }
}
