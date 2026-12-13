use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::HMONITOR;

use crate::gpu::primary_monitor;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MonitorHandle(pub isize);

impl MonitorHandle {
    pub fn from_hmonitor(monitor: HMONITOR) -> Self {
        Self(monitor.0 as isize)
    }

    pub fn hmonitor(self) -> HMONITOR {
        HMONITOR(self.0 as *mut c_void)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowHandle(pub isize);

impl WindowHandle {
    pub fn from_hwnd(hwnd: HWND) -> Self {
        Self(hwnd.0 as isize)
    }

    pub fn hwnd(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureSource {
    Monitor(MonitorHandle),
    Window(WindowHandle),
}

impl CaptureSource {
    pub fn primary() -> Self {
        CaptureSource::Monitor(MonitorHandle::from_hmonitor(primary_monitor()))
    }

    pub fn is_window(self) -> bool {
        matches!(self, CaptureSource::Window(_))
    }
}

impl Default for CaptureSource {
    fn default() -> Self {
        Self::primary()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_round_trip_raw_values() {
        let monitor = MonitorHandle(0x1234);
        assert_eq!(MonitorHandle::from_hmonitor(monitor.hmonitor()), monitor);
        let window = WindowHandle(0x5678);
        assert_eq!(WindowHandle::from_hwnd(window.hwnd()), window);
        assert!(CaptureSource::Window(window).is_window());
        assert!(!CaptureSource::Monitor(monitor).is_window());
    }
}
