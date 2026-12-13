use std::ffi::c_void;
use std::path::PathBuf;

use windows::Graphics::Capture::GraphicsCaptureSession;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GA_ROOTOWNER, GWL_EXSTYLE, GetAncestor, GetClassNameW,
    GetWindowLongW, GetWindowPlacement, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, WINDOWPLACEMENT,
};
use windows::core::{BOOL, PCWSTR, w};

use super::WindowInfo;
use super::icon::{IconCache, message_icons};
use super::process::{ExeCache, file_name};
use super::rules::{
    Candidate, WindowTraits, choose_window, compare_titles, exe_matches, is_capturable, is_listable,
};
use crate::capture::source::WindowHandle;
use windows::Win32::UI::WindowsAndMessaging::HICON;

const TEXT_CAPACITY: usize = 512;
const UWP_FRAME_CLASS: &str = "ApplicationFrameWindow";

struct Probe {
    hwnd: HWND,
    traits: WindowTraits,
    title: String,
    pid: u32,
}

pub fn list_windows() -> Vec<WindowInfo> {
    if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        return Vec::new();
    }
    let own = std::process::id();
    let mut exes = ExeCache::default();
    let mut icons = IconCache::default();
    let probes: Vec<Probe> = top_level_windows()
        .into_iter()
        .filter_map(|hwnd| probe(hwnd, own))
        .filter(|probe| is_listable(&probe.traits))
        .collect();
    let hwnds: Vec<HWND> = probes.iter().map(|probe| probe.hwnd).collect();
    let mut windows: Vec<WindowInfo> = probes
        .iter()
        .zip(message_icons(&hwnds))
        .filter_map(|(probe, sent)| describe(probe, sent, &mut exes, &mut icons))
        .collect();
    windows.sort_by(|a, b| compare_titles(&a.title, &b.title));
    windows
}

pub fn find_window(exe: &str, title: &str) -> Option<WindowHandle> {
    let own = std::process::id();
    let mut exes = ExeCache::default();
    let matches: Vec<(Probe, i64)> = top_level_windows()
        .into_iter()
        .filter_map(|hwnd| probe(hwnd, own))
        .filter(|probe| is_capturable(&probe.traits))
        .filter(|probe| {
            exes.path(app_pid(probe))
                .is_some_and(|path| exe_matches(&file_name(&path), exe))
        })
        .map(|probe| {
            let (w, h) = normal_size(probe.hwnd);
            (probe, i64::from(w) * i64::from(h))
        })
        .collect();
    let candidates: Vec<Candidate<'_>> = matches
        .iter()
        .map(|(probe, area)| Candidate {
            title: &probe.title,
            area: *area,
        })
        .collect();
    choose_window(&candidates, title).map(|i| WindowHandle::from_hwnd(matches[i].0.hwnd))
}

fn describe(
    probe: &Probe,
    sent: Option<HICON>,
    exes: &mut ExeCache,
    icons: &mut IconCache,
) -> Option<WindowInfo> {
    let pid = app_pid(probe);
    let exe_path: PathBuf = exes.path(pid)?;
    let (width, height) = normal_size(probe.hwnd);
    Some(WindowInfo {
        hwnd: probe.hwnd.0 as isize,
        title: probe.title.clone(),
        exe: file_name(&exe_path),
        icon: icons.icon_for(probe.hwnd, sent, &exe_path),
        exe_path,
        pid,
        width: width.max(0) as u32,
        height: height.max(0) as u32,
    })
}

fn top_level_windows() -> Vec<HWND> {
    let mut handles: Vec<HWND> = Vec::new();
    let data = LPARAM(&mut handles as *mut Vec<HWND> as isize);
    let _ = unsafe { EnumWindows(Some(collect_window), data) };
    handles
}

unsafe extern "system" fn collect_window(hwnd: HWND, data: LPARAM) -> BOOL {
    let handles = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
    handles.push(hwnd);
    BOOL(1)
}

fn probe(hwnd: HWND, own_pid: u32) -> Option<Probe> {
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let title = window_text(hwnd);
    let (width, height) = rect_size(hwnd);
    let traits = WindowTraits {
        visible: true,
        cloaked: is_cloaked(hwnd),
        ex_style: unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32,
        root_owner: unsafe { GetAncestor(hwnd, GA_ROOTOWNER) } == hwnd,
        has_title: !title.trim().is_empty(),
        width,
        height,
        own_process: pid == own_pid,
        class: class_name(hwnd),
    };
    Some(Probe {
        hwnd,
        traits,
        title,
        pid,
    })
}

fn app_pid(probe: &Probe) -> u32 {
    if probe.traits.class != UWP_FRAME_CLASS {
        return probe.pid;
    }
    let child = unsafe {
        FindWindowExW(
            Some(probe.hwnd),
            None,
            w!("Windows.UI.Core.CoreWindow"),
            PCWSTR::null(),
        )
    };
    let Ok(child) = child else {
        return probe.pid;
    };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(child, Some(&mut pid)) };
    if pid == 0 { probe.pid } else { pid }
}

fn window_text(hwnd: HWND) -> String {
    let mut buffer = [0u16; TEXT_CAPACITY];
    let len = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn class_name(hwnd: HWND) -> String {
    let mut buffer = [0u16; TEXT_CAPACITY];
    let len = unsafe { GetClassNameW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    let read = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    read.is_ok() && cloaked != 0
}

fn rect_size(hwnd: HWND) -> (i32, i32) {
    let mut rect = RECT::default();
    match unsafe { GetWindowRect(hwnd, &mut rect) } {
        Ok(()) => size_of_rect(&rect),
        Err(_) => (0, 0),
    }
}

fn normal_size(hwnd: HWND) -> (i32, i32) {
    if !unsafe { IsIconic(hwnd) }.as_bool() {
        return rect_size(hwnd);
    }
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    match unsafe { GetWindowPlacement(hwnd, &mut placement) } {
        Ok(()) => size_of_rect(&placement.rcNormalPosition),
        Err(_) => (0, 0),
    }
}

fn size_of_rect(rect: &RECT) -> (i32, i32) {
    (
        (rect.right - rect.left).max(0),
        (rect.bottom - rect.top).max(0),
    )
}
