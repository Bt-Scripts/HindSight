pub mod icon;
pub mod theme;
pub mod tray;

use anyhow::{Context, Result, bail};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{NIN_BALLOONUSERCLICK, NIN_SELECT, NINF_KEY};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, TranslateMessage, WM_APP,
    SetTimer, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};
use windows::core::{PCWSTR, w};

pub const CLASS_NAME: PCWSTR = w!("Hindsight.Main");
pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const WM_APP_ANOTHER_INSTANCE: u32 = WM_APP + 2;
pub const WM_APP_WAKE: u32 = WM_APP + 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiEvent {
    TrayMenu { x: i32, y: i32 },
    TrayOpen,
    BalloonClicked,
    TaskbarCreated,
    ThemeChanged,
    AnotherInstance,
    Hotkey(i32),
    Wake,
    Tick,
}

pub struct UiNotifier<T> {
    hwnd: isize,
    sender: Sender<T>,
}

impl<T> Clone for UiNotifier<T> {
    fn clone(&self) -> Self {
        Self {
            hwnd: self.hwnd,
            sender: self.sender.clone(),
        }
    }
}

impl<T> UiNotifier<T> {
    pub fn new(hwnd: HWND, sender: Sender<T>) -> Self {
        Self {
            hwnd: hwnd.0 as isize,
            sender,
        }
    }

    pub fn send(&self, event: T) {
        if self.sender.send(event).is_ok() {
            let hwnd = HWND(self.hwnd as *mut core::ffi::c_void);
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_APP_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    static EVENTS: RefCell<VecDeque<UiEvent>> = const { RefCell::new(VecDeque::new()) };
}

fn push(event: UiEvent) {
    EVENTS.with(|q| q.borrow_mut().push_back(event));
}

fn pop() -> Option<UiEvent> {
    EVENTS.with(|q| q.borrow_mut().pop_front())
}

pub fn create_main_window() -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).context("getting module handle")?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            bail!("registering window class failed");
        }
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!("Hindsight"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .context("creating main window")
    }
}

pub fn run_loop(mut handle: impl FnMut(UiEvent)) {
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            while let Some(event) = pop() {
                handle(event);
            }
        }
    }
}

pub const STATUS_TIMER_ID: usize = 1;

pub fn start_status_timer(hwnd: HWND, interval_ms: u32) {
    unsafe {
        SetTimer(Some(hwnd), STATUS_TIMER_ID, interval_ms, None);
    }
}

pub fn quit(hwnd: HWND) {
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

fn tray_event(wparam: WPARAM, lparam: LPARAM) -> Option<UiEvent> {
    let code = (lparam.0 as u32) & 0xFFFF;
    let x = (wparam.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    match code {
        c if c == WM_CONTEXTMENU => Some(UiEvent::TrayMenu { x, y }),
        c if c == NIN_SELECT || c == (NIN_SELECT | NINF_KEY) || c == WM_LBUTTONDBLCLK => Some(UiEvent::TrayOpen),
        c if c == NIN_BALLOONUSERCLICK => Some(UiEvent::BalloonClicked),
        _ => None,
    }
}

fn is_theme_change(lparam: LPARAM) -> bool {
    if lparam.0 == 0 {
        return false;
    }
    let text = unsafe { PCWSTR(lparam.0 as *const u16).to_string() };
    text.is_ok_and(|t| t == "ImmersiveColorSet")
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_APP_TRAY => {
            if let Some(event) = tray_event(wparam, lparam) {
                push(event);
            }
            LRESULT(0)
        }
        WM_APP_ANOTHER_INSTANCE => {
            push(UiEvent::AnotherInstance);
            LRESULT(0)
        }
        WM_APP_WAKE => {
            push(UiEvent::Wake);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == STATUS_TIMER_ID => {
            push(UiEvent::Tick);
            LRESULT(0)
        }
        WM_HOTKEY => {
            push(UiEvent::Hotkey(wparam.0 as i32));
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            if is_theme_change(lparam) {
                push(UiEvent::ThemeChanged);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            push(UiEvent::TaskbarCreated);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
