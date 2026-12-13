use hindsight_core::capture::{MonitorInfo, WindowInfo, list_monitors, list_windows};

use crate::gui::{AppChoice, ScreenChoice, SourcesBackend, Thumb};

pub struct SystemSources;

impl SourcesBackend for SystemSources {
    fn screens(&self) -> Vec<ScreenChoice> {
        list_monitors().iter().map(screen_choice).collect()
    }

    fn apps(&self) -> Vec<AppChoice> {
        let own = std::process::id();
        list_windows()
            .into_iter()
            .filter(|w| w.pid != own)
            .map(app_choice)
            .collect()
    }
}

fn screen_choice(monitor: &MonitorInfo) -> ScreenChoice {
    ScreenChoice {
        device: monitor.device.clone(),
        name: monitor.name.clone(),
        detail: screen_detail(monitor),
        primary: monitor.primary,
    }
}

fn screen_detail(monitor: &MonitorInfo) -> String {
    let mut parts = vec![format!("{} \u{00D7} {}", monitor.width, monitor.height)];
    if monitor.refresh_hz > 0 {
        parts.push(format!("{} Hz", monitor.refresh_hz));
    }
    if monitor.primary {
        parts.push("Primary".to_string());
    }
    parts.join(" \u{00B7} ")
}

fn app_choice(window: WindowInfo) -> AppChoice {
    AppChoice {
        detail: window.exe.clone(),
        exe: window.exe,
        title: window.title,
        icon: window.icon.map(|i| Thumb {
            width: i.width,
            height: i.height,
            bgra: i.bgra,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(primary: bool, refresh_hz: u32) -> MonitorInfo {
        MonitorInfo {
            device: "\\\\.\\DISPLAY1".into(),
            name: "DELL U2720Q".into(),
            width: 2560,
            height: 1440,
            refresh_hz,
            primary,
            index: 1,
        }
    }

    #[test]
    fn screen_detail_lists_size_rate_and_primary() {
        assert_eq!(screen_detail(&monitor(true, 144)), "2560 \u{00D7} 1440 \u{00B7} 144 Hz \u{00B7} Primary");
        assert_eq!(screen_detail(&monitor(false, 0)), "2560 \u{00D7} 1440");
    }

    #[test]
    fn screen_choice_keeps_device_and_name() {
        let choice = screen_choice(&monitor(false, 60));
        assert_eq!(choice.device, "\\\\.\\DISPLAY1");
        assert_eq!(choice.name, "DELL U2720Q");
        assert!(!choice.primary);
    }
}
