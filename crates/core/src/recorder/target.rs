use std::time::Duration;

use crate::capture::{
    CaptureSource, CaptureTarget, Resolved, display_name, monitor_name, resolve, target_label,
};

pub const TARGET_POLL: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    Found {
        source: CaptureSource,
        label: String,
    },
    Missing {
        name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Capture(CaptureSource),
    FallBackToPrimary,
    Wait,
}

pub fn plan(target: &CaptureTarget, resolved: Resolved) -> Plan {
    match (resolved.source(), target) {
        (Some(source), _) => Plan::Capture(source),
        (None, CaptureTarget::Window { .. }) => Plan::Wait,
        (None, _) => Plan::FallBackToPrimary,
    }
}

pub fn waiting_name(target: &CaptureTarget) -> String {
    match target {
        CaptureTarget::Window { exe, title } => display_name(exe, title),
        other => target_label(other),
    }
}

pub fn lookup(target: &CaptureTarget) -> Lookup {
    match plan(target, resolve(target)) {
        Plan::Capture(source) => Lookup::Found {
            source,
            label: source_label(target, source),
        },
        Plan::Wait => Lookup::Missing {
            name: waiting_name(target),
        },
        Plan::FallBackToPrimary => {
            tracing::warn!("capture target {target:?} not found; recording the primary monitor");
            let source = CaptureSource::primary();
            Lookup::Found {
                source,
                label: source_label(&CaptureTarget::PrimaryMonitor, source),
            }
        }
    }
}

fn source_label(target: &CaptureTarget, source: CaptureSource) -> String {
    match source {
        CaptureSource::Monitor(monitor) => {
            monitor_name(monitor).unwrap_or_else(|| target_label(target))
        }
        CaptureSource::Window(_) => waiting_name(target),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{MonitorHandle, WindowHandle};

    fn window() -> CaptureTarget {
        CaptureTarget::Window {
            exe: "VALORANT-Win64-Shipping.exe".into(),
            title: "VALORANT".into(),
        }
    }

    #[test]
    fn missing_window_waits_instead_of_recording_the_desktop() {
        assert_eq!(plan(&window(), Resolved::NotFound), Plan::Wait);
    }

    #[test]
    fn missing_monitor_falls_back_to_primary() {
        let monitor = CaptureTarget::Monitor {
            device: r"\\.\DISPLAY9".into(),
        };
        assert_eq!(plan(&monitor, Resolved::NotFound), Plan::FallBackToPrimary);
    }

    #[test]
    fn found_targets_are_captured() {
        let hwnd = WindowHandle(42);
        assert_eq!(
            plan(&window(), Resolved::Window(hwnd)),
            Plan::Capture(CaptureSource::Window(hwnd))
        );
        let monitor = MonitorHandle(7);
        assert_eq!(
            plan(&CaptureTarget::PrimaryMonitor, Resolved::Monitor(monitor)),
            Plan::Capture(CaptureSource::Monitor(monitor))
        );
    }

    #[test]
    fn waiting_name_uses_the_exe_stem() {
        assert_eq!(waiting_name(&window()), "VALORANT");
    }

    #[test]
    fn missing_window_lookup_reports_its_name() {
        let target = CaptureTarget::Window {
            exe: "no-such-hindsight-game-Win64-Shipping.exe".into(),
            title: String::new(),
        };
        assert_eq!(
            lookup(&target),
            Lookup::Missing {
                name: "no-such-hindsight-game".into()
            }
        );
    }
}
