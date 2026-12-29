use anyhow::{Context, Result};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, IsIconic, IsWindow,
    HWND_BOTTOM, SW_RESTORE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, WINDOW_EX_STYLE, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_XBUTTONDOWN, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_PARENTNOTIFY,
    WM_RBUTTONUP, WM_SIZE, WM_SYSCHAR, WM_SYSKEYDOWN, WM_TIMER, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW,
};
use windows::core::{PCWSTR, w};

use super::model::{ShareOutcome, StatusModel};
use super::win32::{
    apply_dark_frame, cursor_monitor_dpi, initial_frame, min_track, mods, point, quiet_frame, register_class, track_leave,
};
use super::state::{Deferred, WindowParams, WindowState};
use super::folder;
use crate::config::Config;
use crate::share::ShareStage;

const CLASS_NAME: PCWSTR = w!("Hindsight.Window");
const WM_MOUSELEAVE: u32 = 0x02A3;
const VK_MBUTTON: u32 = 0x04;
const VK_XBUTTON1: u32 = 0x05;
const VK_XBUTTON2: u32 = 0x06;
const NO_ACTIVATE_ENV: &str = "HINDSIGHT_TEST_NOACTIVATE";

type Shared = RefCell<WindowState>;

type Pending = Box<dyn FnOnce(&mut WindowState)>;

pub struct MainWindow {
    hwnd: HWND,
    state: Rc<Shared>,
    pending: RefCell<Vec<Pending>>,
}

impl MainWindow {
    pub fn open(params: WindowParams) -> Result<Self> {
        register_class(CLASS_NAME, Some(window_proc))?;
        let quiet = std::env::var(NO_ACTIVATE_ENV).is_ok_and(|v| v == "1");
        let (dpi, frame) = match quiet.then(quiet_frame).flatten() {
            Some(placed) => placed,
            None => {
                let dpi = cursor_monitor_dpi();
                (dpi, initial_frame(dpi, dpi as f32 / 96.0))
            }
        };
        let scale = dpi as f32 / 96.0;
        let state = Rc::new(RefCell::new(WindowState::new(params, scale, quiet)?));
        let raw = Rc::into_raw(Rc::clone(&state));
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
        let created = unsafe {
            let instance = GetModuleHandleW(None).context("getting module handle")?;
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS_NAME,
                w!("Hindsight"),
                style,
                frame.left,
                frame.top,
                frame.right - frame.left,
                frame.bottom - frame.top,
                None,
                None,
                Some(instance.into()),
                Some(raw.cast()),
            )
        };
        let hwnd = match created {
            Ok(hwnd) => hwnd,
            Err(e) => {
                if !state.borrow().attached {
                    unsafe { drop(Rc::from_raw(raw)) };
                }
                return Err(e).context("creating the Hindsight window");
            }
        };
        apply_dark_frame(hwnd);
        show(hwnd, quiet);
        Ok(Self { hwnd, state, pending: RefCell::new(Vec::new()) })
    }

    fn is_quiet(&self) -> bool {
        self.state.try_borrow().is_ok_and(|s| s.quiet)
    }

    pub fn is_open(&self) -> bool {
        let alive = unsafe { IsWindow(Some(self.hwnd)).as_bool() };
        alive && !self.state.try_borrow().is_ok_and(|s| s.closed)
    }

    pub fn bring_to_front(&self) {
        if self.is_quiet() {
            return;
        }
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn close(&self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    pub fn set_status(&self, status: StatusModel) {
        self.update(|s| s.set_status(status));
    }

    pub fn set_config(&self, config: Config) {
        self.update(|s| s.set_config(config));
    }

    #[cfg(test)]
    pub fn show_page(&self, page: super::ui::Page) {
        self.update(|s| s.activate(super::ui::Id::Nav(page)));
    }

    pub fn refresh_clips(&self) {
        self.update(WindowState::refresh_clips);
    }

    pub fn thumbnails_updated(&self) {
        self.update(WindowState::thumbnails_updated);
    }

    pub fn levels_updated(&self) {
        self.update(WindowState::levels_updated);
    }

    pub fn share_finished(&self, clip: Option<&Path>, outcome: ShareOutcome, show: bool) {
        let clip = clip.map(Path::to_path_buf);
        self.update_later(move |s| s.share_finished(clip.as_deref(), outcome, show));
    }

    pub fn share_stage(&self, clip: &Path, stage: ShareStage) {
        let clip = clip.to_path_buf();
        self.update_later(move |s| s.share_stage(clip, stage));
    }

    pub fn copy_finished(&self, clip: PathBuf, result: Result<(), String>) {
        self.update_later(move |s| s.copy_finished(&clip, result));
    }

    pub fn fetch_progress(&self, clip: &Path, percent: u8) {
        let clip = clip.to_path_buf();
        self.update_later(move |s| s.fetch_progress(clip, percent));
    }

    pub fn fetch_finished(&self, clip: PathBuf, result: Result<(), String>) {
        self.update_later(move |s| s.fetch_finished(&clip, result));
    }

    fn update_later(&self, change: impl FnOnce(&mut WindowState) + 'static) {
        self.pending.borrow_mut().push(Box::new(change));
        self.update(|_| {});
    }

    fn update(&self, change: impl FnOnce(&mut WindowState)) {
        match self.state.try_borrow_mut() {
            Ok(mut state) if !state.closed => {
                for apply in self.pending.take() {
                    apply(&mut state);
                }
                change(&mut state);
            }
            Ok(_) => {}
            Err(_) => tracing::warn!("window is busy, update deferred"),
        }
    }
}

impl Drop for MainWindow {
    fn drop(&mut self) {
        if unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            self.close();
        }
    }
}

fn show(hwnd: HWND, quiet: bool) {
    unsafe {
        if quiet {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn shared(hwnd: HWND) -> Option<&'static Shared> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Shared;
    unsafe { ptr.as_ref() }
}

fn with_state<R>(hwnd: HWND, run: impl FnOnce(&mut WindowState) -> R) -> Option<R> {
    let cell = shared(hwnd)?;
    let mut state = cell.try_borrow_mut().ok()?;
    Some(run(&mut state))
}

fn is_quiet(hwnd: HWND) -> bool {
    with_state(hwnd, |s| s.quiet).unwrap_or(false)
}

fn run_deferred(hwnd: HWND) {
    let Some(Some(job)) = with_state(hwnd, |s| s.deferred.take()) else {
        return;
    };
    match job {
        Deferred::PickFolder(start) => {
            let result = folder::pick(hwnd, &start);
            with_state(hwnd, |s| s.folder_picked(result));
        }
    }
}

fn dpi_changed(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    let dpi = (wparam.0 & 0xFFFF) as u32;
    with_state(hwnd, |s| s.dpi_changed(dpi));
    let suggested = lparam.0 as *const RECT;
    if let Some(r) = unsafe { suggested.as_ref() } {
        unsafe {
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

fn key(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let handled = with_state(hwnd, |s| s.key_down(wparam.0 as u32, mods())).unwrap_or(false);
    if handled { LRESULT(0) } else { unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) } }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let result = dispatch(hwnd, msg, wparam, lparam);
    run_deferred(hwnd);
    result
}

fn dispatch(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    match msg {
        WM_NCCREATE => {
            let create = lparam.0 as *const CREATESTRUCTW;
            if let Some(create) = unsafe { create.as_ref() } {
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize) };
                with_state(hwnd, |s| {
                    s.hwnd = hwnd;
                    s.attached = true;
                });
            }
            default()
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe { BeginPaint(hwnd, &mut ps) };
            with_state(hwnd, WindowState::paint);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            let (w, h) = ((lparam.0 & 0xFFFF) as u32, ((lparam.0 >> 16) & 0xFFFF) as u32);
            with_state(hwnd, |s| s.resized(w, h));
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            min_track(hwnd, lparam);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            dpi_changed(hwnd, wparam, lparam);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(lparam);
            let entered = with_state(hwnd, |s| {
                let entered = s.input.mouse.is_none();
                s.mouse_move(x, y);
                entered
            });
            if entered == Some(true) {
                track_leave(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_state(hwnd, WindowState::mouse_leave);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point(lparam);
            if !is_quiet(hwnd) {
                unsafe {
                    let _ = SetFocus(Some(hwnd));
                    SetCapture(hwnd);
                }
            }
            with_state(hwnd, |s| s.mouse_down(x, y));
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point(lparam);
            if !is_quiet(hwnd) {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            with_state(hwnd, |s| s.mouse_up(x, y));
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = point(lparam);
            with_state(hwnd, |s| s.right_click(x, y));
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            with_state(hwnd, |s| s.wheel(delta));
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => key(hwnd, msg, wparam, lparam),
        WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
            let vk = match (msg, (wparam.0 >> 16) & 0xFFFF) {
                (WM_MBUTTONDOWN, _) => VK_MBUTTON,
                (_, 1) => VK_XBUTTON1,
                _ => VK_XBUTTON2,
            };
            let capturing = with_state(hwnd, |s| {
                let capturing = s.settings.capturing_ptt;
                if capturing {
                    s.capture_ptt(vk);
                    s.swallow_char = false;
                }
                capturing
            });
            if capturing == Some(true) { LRESULT(1) } else { default() }
        }
        WM_SYSCHAR => {
            let swallow = with_state(hwnd, |s| std::mem::take(&mut s.swallow_char)).unwrap_or(false);
            if swallow { LRESULT(0) } else { default() }
        }
        WM_TIMER => {
            with_state(hwnd, |s| s.timer(wparam.0));
            LRESULT(0)
        }
        WM_PARENTNOTIFY => {
            if (wparam.0 & 0xFFFF) as u32 == WM_LBUTTONDOWN {
                with_state(hwnd, WindowState::video_clicked);
            }
            default()
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            with_state(hwnd, WindowState::destroy);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *const Shared;
            if !ptr.is_null() {
                unsafe { drop(Rc::from_raw(ptr)) };
            }
            default()
        }
        _ => default(),
    }
}
