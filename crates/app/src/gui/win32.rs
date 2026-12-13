use anyhow::{Context, Result, bail};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HICON, MONITORINFOF_PRIMARY, IDC_ARROW, IMAGE_ICON, LR_SHARED, LoadCursorW, LoadImageW, MINMAXINFO, RegisterClassExW,
    WINDOW_EX_STYLE, WNDCLASSEXW, WNDPROC, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, PCWSTR};

use super::keys::Mods;
use super::tokens::{CAPTION_COLORREF, DEFAULT_H, DEFAULT_W, MIN_H, MIN_W};

const APP_ICON_ID: usize = 1;
static REGISTERED: AtomicBool = AtomicBool::new(false);

pub fn register_class(class_name: PCWSTR, proc: WNDPROC) -> Result<()> {
    if REGISTERED.load(Ordering::Acquire) {
        return Ok(());
    }
    unsafe {
        let instance = GetModuleHandleW(None).context("getting module handle")?;
        let icon = LoadImageW(Some(instance.into()), PCWSTR(APP_ICON_ID as *const u16), IMAGE_ICON, 0, 0, LR_SHARED)
            .map(|h| HICON(h.0))
            .unwrap_or_default();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: proc,
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icon,
            hIconSm: icon,
            lpszClassName: class_name,
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            bail!("registering the window class failed");
        }
    }
    REGISTERED.store(true, Ordering::Release);
    Ok(())
}

pub fn cursor_monitor_dpi() -> u32 {
    let mut point = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut point);
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let (mut x, mut y) = (96u32, 96u32);
        match GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) {
            Ok(()) => x.max(96),
            Err(_) => 96,
        }
    }
}

pub fn frame_size(width: f32, height: f32, dpi: u32) -> (i32, i32) {
    let mut rect = RECT { left: 0, top: 0, right: width.round() as i32, bottom: height.round() as i32 };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rect, WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, false, WINDOW_EX_STYLE(0), dpi);
    }
    (rect.right - rect.left, rect.bottom - rect.top)
}

pub fn initial_frame(dpi: u32, scale: f32) -> RECT {
    let (w, h) = frame_size(DEFAULT_W * scale, DEFAULT_H * scale, dpi);
    let mut point = POINT::default();
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetCursorPos(&mut point);
        let _ = GetMonitorInfoW(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST), &mut info);
    }
    let work = info.rcWork;
    let w = w.min(work.right - work.left);
    let h = h.min(work.bottom - work.top);
    let left = work.left + ((work.right - work.left) - w) / 2;
    let top = work.top + ((work.bottom - work.top) - h) / 2;
    RECT { left, top, right: left + w, bottom: top + h }
}

unsafe extern "system" fn collect_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let list = data.0 as *mut Vec<HMONITOR>;
    if let Some(list) = unsafe { list.as_mut() } {
        list.push(monitor);
    }
    BOOL(1)
}

fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFO> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool().then_some(info)
}

fn monitor_dpi(monitor: HMONITOR) -> u32 {
    let (mut x, mut y) = (96u32, 96u32);
    match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) } {
        Ok(()) => x.max(96),
        Err(_) => 96,
    }
}

pub fn quiet_frame() -> Option<(u32, RECT)> {
    let mut monitors: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect_monitor), LPARAM(&mut monitors as *mut Vec<HMONITOR> as isize));
    }
    let (monitor, info) = monitors
        .into_iter()
        .filter_map(|m| monitor_info(m).map(|info| (m, info)))
        .find(|(_, info)| info.dwFlags & MONITORINFOF_PRIMARY == 0)?;
    let dpi = monitor_dpi(monitor);
    let scale = dpi as f32 / 96.0;
    let (w, h) = frame_size(DEFAULT_W * scale, DEFAULT_H * scale, dpi);
    let work = info.rcWork;
    let w = w.min(work.right - work.left);
    let h = h.min(work.bottom - work.top);
    Some((dpi, RECT { left: work.left, top: work.top, right: work.left + w, bottom: work.top + h }))
}

pub fn apply_dark_frame(hwnd: HWND) {
    let dark = BOOL(1);
    let caption = CAPTION_COLORREF;
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const BOOL).cast(), 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, (&caption as *const u32).cast(), 4);
    }
}

pub fn point(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16;
    (f32::from(x), f32::from(y))
}

pub fn mods() -> Mods {
    let down = |vk: i32| unsafe { GetKeyState(vk) } < 0;
    Mods { ctrl: down(0x11), alt: down(0x12), shift: down(0x10), win: down(0x5B) || down(0x5C) }
}

pub fn track_leave(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe {
        let _ = TrackMouseEvent(&mut track);
    }
}

pub fn min_track(hwnd: HWND, lparam: LPARAM) {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    let scale = dpi as f32 / 96.0;
    let (w, h) = frame_size(MIN_W * scale, MIN_H * scale, dpi);
    let info = lparam.0 as *mut MINMAXINFO;
    if let Some(info) = unsafe { info.as_mut() } {
        info.ptMinTrackSize = POINT { x: w, y: h };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_unpacks_signed_coordinates() {
        assert_eq!(point(LPARAM(0x0010_0020)), (32.0, 16.0));
        assert_eq!(point(LPARAM(0xFFFF_FFFE)), (-2.0, -1.0));
    }
}
