use std::error::Error;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use hindsight_core::capture::{CaptureTarget, Resolved, list_monitors, resolve};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetMonitorInfoW, HMONITOR,
    InvalidateRect, MONITORINFO, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassW, SW_SHOWNOACTIVATE, SetTimer, ShowWindow,
    TranslateMessage, WM_CLOSE, WM_DESTROY, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW,
};
use windows::core::{HSTRING, w};

pub const TITLE: &str = "Hindsight probe window";
const WINDOW_SIZE: (i32, i32) = (640, 400);

pub fn probe_rect() -> RECT {
    let secondary = list_monitors().into_iter().find(|m| !m.primary);
    let work = secondary.and_then(|m| {
        println!(
            "WINDOW placing the test window on {} ({})",
            m.device, m.name
        );
        match resolve(&CaptureTarget::Monitor { device: m.device }) {
            Resolved::Monitor(handle) => work_area(handle.hmonitor()),
            _ => None,
        }
    });
    let (x, y) = work.map_or((120, 120), |r| (r.left + 60, r.top + 60));
    RECT {
        left: x,
        top: y,
        right: x + WINDOW_SIZE.0,
        bottom: y + WINDOW_SIZE.1,
    }
}

fn work_area(monitor: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info.rcWork)
}

pub struct TestWindow {
    pub hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl TestWindow {
    pub fn open(rect: RECT) -> Result<Self, Box<dyn Error>> {
        let (tx, rx) = mpsc::channel();
        let thread = thread::spawn(move || match create_window(rect) {
            Ok(hwnd) => {
                let _ = tx.send(Ok(hwnd.0 as isize));
                pump_messages();
            }
            Err(err) => {
                let _ = tx.send(Err(err.to_string()));
            }
        });
        let hwnd = rx.recv_timeout(Duration::from_secs(5))??;
        Ok(Self {
            hwnd,
            thread: Some(thread),
        })
    }

    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let hwnd = HWND(self.hwnd as *mut std::ffi::c_void);
        let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn create_window(rect: RECT) -> windows::core::Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None) }?;
    let class_name = w!("HindsightTargetsProbe");
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe { RegisterClassW(&class) };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_NOACTIVATE,
            class_name,
            &HSTRING::from(TITLE),
            WS_OVERLAPPEDWINDOW,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }?;
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), 1, 16, None);
    }
    Ok(hwnd)
}

fn pump_messages() {
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            LRESULT(0)
        }
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let mut client = RECT::default();
    unsafe {
        let hdc = BeginPaint(hwnd, &mut ps);
        let _ = GetClientRect(hwnd, &mut client);
        let x = (GetTickCount64() / 3 % client.right.max(1) as u64) as i32;
        let bar = RECT {
            left: x,
            right: x + 48,
            ..client
        };
        for (rect, color) in [(client, 0x0030_2020), (bar, 0x0000_C0FF)] {
            let brush = CreateSolidBrush(COLORREF(color));
            FillRect(hdc, &rect, brush);
            let _ = DeleteObject(brush.into());
        }
        let _ = EndPaint(hwnd, &ps);
    }
}
