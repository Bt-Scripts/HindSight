use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW,
    HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::core::{BOOL, PCWSTR};

use super::MonitorInfo;
use super::display_names::{self, wide_to_string};
use super::rules::assign_indices;
use crate::capture::source::MonitorHandle;

const MONITORINFOF_PRIMARY: u32 = 1;

struct RawMonitor {
    handle: MonitorHandle,
    device: [u16; 32],
    rect: RECT,
    primary: bool,
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    described().into_iter().map(|(_, info)| info).collect()
}

pub fn find_monitor(device: &str) -> Option<MonitorHandle> {
    raw_monitors()
        .into_iter()
        .find(|raw| wide_to_string(&raw.device).eq_ignore_ascii_case(device))
        .map(|raw| raw.handle)
}

pub fn monitor_label(handle: MonitorHandle) -> Option<String> {
    described()
        .into_iter()
        .find(|(h, _)| *h == handle)
        .map(|(_, info)| info.name)
}

fn described() -> Vec<(MonitorHandle, MonitorInfo)> {
    let raw = raw_monitors();
    let names = display_names::friendly_names();
    let positions: Vec<(i32, i32)> = raw.iter().map(|m| (m.rect.left, m.rect.top)).collect();
    let indices = assign_indices(&positions);
    let mut monitors: Vec<(MonitorHandle, MonitorInfo)> = raw
        .iter()
        .zip(indices)
        .map(|(monitor, index)| (monitor.handle, describe(monitor, index, &names)))
        .collect();
    monitors.sort_by_key(|(_, info)| info.index);
    monitors
}

fn describe(
    monitor: &RawMonitor,
    index: u32,
    names: &[display_names::FriendlyName],
) -> MonitorInfo {
    let device = wide_to_string(&monitor.device);
    let (width, height, refresh_hz) = current_mode(&monitor.device).unwrap_or((
        (monitor.rect.right - monitor.rect.left).max(0) as u32,
        (monitor.rect.bottom - monitor.rect.top).max(0) as u32,
        0,
    ));
    MonitorInfo {
        name: display_names::lookup(names, &device).unwrap_or_else(|| format!("Display {index}")),
        device,
        width,
        height,
        refresh_hz,
        primary: monitor.primary,
        index,
    }
}

fn raw_monitors() -> Vec<RawMonitor> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    let data = LPARAM(&mut handles as *mut Vec<HMONITOR> as isize);
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(collect_monitor), data) };
    handles.into_iter().filter_map(raw_monitor).collect()
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    let handles = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
    handles.push(monitor);
    BOOL(1)
}

fn raw_monitor(monitor: HMONITOR) -> Option<RawMonitor> {
    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    let ok = unsafe {
        GetMonitorInfoW(
            monitor,
            &mut info as *mut MONITORINFOEXW as *mut MONITORINFO,
        )
    };
    ok.as_bool().then_some(RawMonitor {
        handle: MonitorHandle::from_hmonitor(monitor),
        device: info.szDevice,
        rect: info.monitorInfo.rcMonitor,
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
    })
}

fn current_mode(device: &[u16; 32]) -> Option<(u32, u32, u32)> {
    let mut mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let ok =
        unsafe { EnumDisplaySettingsW(PCWSTR(device.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) };
    (ok.as_bool() && mode.dmPelsWidth > 0).then_some((
        mode.dmPelsWidth,
        mode.dmPelsHeight,
        mode.dmDisplayFrequency,
    ))
}
