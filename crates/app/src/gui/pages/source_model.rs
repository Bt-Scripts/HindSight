use crate::config::{Capture, CaptureSource, Config, exe_stem};
use crate::gui::model::{AppChoice, ScreenChoice, Thumb};

pub const NOT_RUNNING: &str = "Not running \u{00B7} recording starts when it opens";
const NOT_CONNECTED: &str = "Not connected";
const PRIMARY_NAME: &str = "Primary screen";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceLists {
    pub screens: Vec<ScreenChoice>,
    pub apps: Vec<AppChoice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceRow {
    Screen(usize),
    App(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceGlyph {
    Screen,
    App { exe: String, icon: Option<Thumb> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceView {
    pub glyph: SourceGlyph,
    pub name: String,
    pub detail: String,
    pub missing: bool,
}

pub fn display_title(app: &AppChoice) -> &str {
    if app.title.trim().is_empty() { exe_stem(&app.exe) } else { &app.title }
}

fn same_exe(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

pub fn selected_row(capture: &Capture, lists: &SourceLists) -> Option<SourceRow> {
    match capture.source {
        CaptureSource::Primary => lists.screens.iter().position(|s| s.primary).map(SourceRow::Screen),
        CaptureSource::Monitor => {
            lists.screens.iter().position(|s| same_exe(&s.device, &capture.monitor)).map(SourceRow::Screen)
        }
        CaptureSource::Window => {
            let exact = lists
                .apps
                .iter()
                .position(|a| same_exe(&a.exe, &capture.window_exe) && a.title == capture.window_title);
            exact
                .or_else(|| lists.apps.iter().position(|a| same_exe(&a.exe, &capture.window_exe)))
                .map(SourceRow::App)
        }
    }
}

pub fn current(capture: &Capture, lists: &SourceLists) -> SourceView {
    match selected_row(capture, lists) {
        Some(SourceRow::Screen(i)) => match lists.screens.get(i) {
            Some(screen) => screen_view(screen),
            None => fallback(capture),
        },
        Some(SourceRow::App(i)) => match lists.apps.get(i) {
            Some(app) => SourceView {
                glyph: SourceGlyph::App { exe: app.exe.clone(), icon: app.icon.clone() },
                name: display_title(app).to_string(),
                detail: app.detail.clone(),
                missing: false,
            },
            None => fallback(capture),
        },
        None => fallback(capture),
    }
}

fn screen_view(screen: &ScreenChoice) -> SourceView {
    SourceView { glyph: SourceGlyph::Screen, name: screen.name.clone(), detail: screen.detail.clone(), missing: false }
}

fn fallback(capture: &Capture) -> SourceView {
    match capture.source {
        CaptureSource::Primary => {
            SourceView { glyph: SourceGlyph::Screen, name: PRIMARY_NAME.to_string(), detail: String::new(), missing: false }
        }
        CaptureSource::Monitor => SourceView {
            glyph: SourceGlyph::Screen,
            name: device_name(&capture.monitor).to_string(),
            detail: NOT_CONNECTED.to_string(),
            missing: false,
        },
        CaptureSource::Window => {
            let title = capture.window_title.trim();
            let name = if title.is_empty() { exe_stem(&capture.window_exe) } else { title };
            SourceView {
                glyph: SourceGlyph::App { exe: capture.window_exe.clone(), icon: None },
                name: name.to_string(),
                detail: capture.window_exe.clone(),
                missing: true,
            }
        }
    }
}

pub fn device_name(device: &str) -> &str {
    device.strip_prefix("\\\\.\\").unwrap_or(device)
}

pub fn capture_for(row: SourceRow, lists: &SourceLists) -> Option<Capture> {
    match row {
        SourceRow::Screen(i) => {
            lists.screens.get(i).map(|s| if s.primary { Capture::primary() } else { Capture::monitor(&s.device) })
        }
        SourceRow::App(i) => lists.apps.get(i).map(|a| Capture::window(&a.exe, &a.title)),
    }
}

pub fn apply_row(config: &Config, row: SourceRow, lists: &SourceLists) -> Option<Config> {
    capture_for(row, lists).map(|target| Config { capture: config.capture.with_target(&target), ..config.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::fake_sources::FakeSources;
    use crate::gui::model::SourcesBackend;

    fn lists() -> SourceLists {
        SourceLists { screens: FakeSources.screens(), apps: FakeSources.apps() }
    }

    #[test]
    fn primary_selects_the_primary_screen() {
        let lists = lists();
        assert_eq!(selected_row(&Capture::primary(), &lists), Some(SourceRow::Screen(0)));
        let view = current(&Capture::primary(), &lists);
        assert_eq!(view.name, "Display 1");
        assert_eq!(view.detail, "2560 \u{00D7} 1440 \u{00B7} 144 Hz \u{00B7} Primary");
        assert_eq!(view.glyph, SourceGlyph::Screen);
    }

    #[test]
    fn monitor_matches_device_case_insensitively() {
        let lists = lists();
        let capture = Capture::monitor("\\\\.\\display2");
        assert_eq!(selected_row(&capture, &lists), Some(SourceRow::Screen(1)));
        assert_eq!(current(&capture, &lists).name, "Display 2");
    }

    #[test]
    fn unplugged_monitor_shows_device_name() {
        let view = current(&Capture::monitor("\\\\.\\DISPLAY7"), &lists());
        assert_eq!(view.name, "DISPLAY7");
        assert_eq!(view.detail, "Not connected");
        assert!(!view.missing);
    }

    #[test]
    fn running_app_uses_its_icon_and_title() {
        let lists = lists();
        let view = current(&Capture::window("VALORANT.EXE", "old title"), &lists);
        assert_eq!(view.name, "VALORANT");
        assert_eq!(view.detail, "valorant.exe");
        assert!(matches!(view.glyph, SourceGlyph::App { icon: Some(_), .. }));
        assert!(!view.missing);
    }

    #[test]
    fn missing_app_stays_the_current_choice() {
        let lists = lists();
        let capture = Capture::window("apex.exe", "Apex Legends");
        assert_eq!(selected_row(&capture, &lists), None);
        let view = current(&capture, &lists);
        assert_eq!(view.name, "Apex Legends");
        assert!(view.missing);
        let untitled = current(&Capture::window("apex.exe", ""), &lists);
        assert_eq!(untitled.name, "apex");
    }

    #[test]
    fn no_screens_still_names_the_primary() {
        let view = current(&Capture::primary(), &SourceLists::default());
        assert_eq!(view.name, "Primary screen");
    }

    #[test]
    fn rows_map_to_capture_sections() {
        let lists = lists();
        let base = Config::default();
        let primary = apply_row(&base, SourceRow::Screen(0), &lists).expect("primary");
        assert_eq!(primary.capture, Capture::primary());
        let second = apply_row(&base, SourceRow::Screen(1), &lists).expect("second");
        assert_eq!(second.capture, Capture::monitor("\\\\.\\DISPLAY2"));
        let app = apply_row(&base, SourceRow::App(1), &lists).expect("app");
        assert_eq!(app.capture, Capture::window("cs2.exe", "Counter-Strike 2"));
        assert_eq!(app.video, base.video);
        assert_eq!(apply_row(&base, SourceRow::App(42), &lists), None);
    }

    #[test]
    fn picking_a_source_keeps_autosave_choices() {
        let lists = lists();
        let base = Config {
            capture: Capture { autosave_on_close: false, autosave_seconds: 0, ..Capture::primary() },
            ..Config::default()
        };
        let app = apply_row(&base, SourceRow::App(0), &lists).expect("app");
        assert!(app.capture.is_app());
        assert!(!app.capture.autosave_on_close);
        assert_eq!(app.capture.autosave_seconds, 0);
    }
}
