use anyhow::{Result, bail};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON, NIIF_NOSOUND,
    NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetSystemMetrics, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXICON, SM_CXSMICON, SM_MENUDROPALIGNMENT,
    SetForegroundWindow, SetMenuDefaultItem, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_NULL,
};
use windows::core::{HSTRING, PCWSTR};

use super::WM_APP_TRAY;
use super::icon::{OwnedIcon, from_rgba};
use super::theme::taskbar_is_light;
use crate::art::{MarkStyle, palette, render_mark};

const TRAY_ID: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayState {
    Idle,
    Recording,
    Paused,
    Error,
}

pub enum MenuEntry {
    Label(String),
    Item {
        id: u32,
        label: String,
        checked: bool,
        enabled: bool,
        default: bool,
    },
    Separator,
}

impl MenuEntry {
    pub fn action(id: u32, label: &str) -> Self {
        Self::Item {
            id,
            label: label.to_string(),
            checked: false,
            enabled: true,
            default: false,
        }
    }
}

pub struct Tray {
    hwnd: HWND,
    small: OwnedIcon,
    large: OwnedIcon,
    state: TrayState,
    tooltip: String,
}

impl Tray {
    pub fn new(hwnd: HWND) -> Result<Self> {
        let state = TrayState::Idle;
        let tray = Self {
            hwnd,
            small: render_small(hwnd, state)?,
            large: render_large(hwnd)?,
            state,
            tooltip: "Hindsight".to_string(),
        };
        tray.add()?;
        Ok(tray)
    }

    pub fn add(&self) -> Result<()> {
        let mut data = self.base(NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP);
        data.uCallbackMessage = WM_APP_TRAY;
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                bail!("adding tray icon failed");
            }
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        Ok(())
    }

    pub fn set_state(&mut self, state: TrayState, tooltip: &str) -> Result<()> {
        if state == self.state && tooltip == self.tooltip {
            return Ok(());
        }
        if state != self.state {
            self.small = render_small(self.hwnd, state)?;
            self.state = state;
        }
        self.tooltip = tooltip.to_string();
        self.modify()
    }

    pub fn refresh_icons(&mut self) -> Result<()> {
        self.small = render_small(self.hwnd, self.state)?;
        self.large = render_large(self.hwnd)?;
        self.modify()
    }

    pub fn notify(&self, title: &str, body: &str) {
        let mut data = self.base(NIF_INFO);
        copy_wide(&mut data.szInfoTitle, title);
        copy_wide(&mut data.szInfo, body);
        data.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_NOSOUND;
        data.hBalloonIcon = self.large.0;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }

    pub fn show_menu(&self, x: i32, y: i32, entries: &[MenuEntry]) -> Option<u32> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            for entry in entries {
                append_entry(menu, entry);
            }
            let align = if GetSystemMetrics(SM_MENUDROPALIGNMENT) != 0 {
                TPM_RIGHTALIGN
            } else {
                TPM_LEFTALIGN
            };
            let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_BOTTOMALIGN | align;
            let _ = SetForegroundWindow(self.hwnd);
            let chosen = TrackPopupMenuEx(menu, flags.0, x, y, self.hwnd, None);
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            (chosen.0 > 0).then_some(chosen.0 as u32)
        }
    }

    fn modify(&self) -> Result<()> {
        let data = self.base(NIF_ICON | NIF_TIP | NIF_SHOWTIP);
        unsafe {
            if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                bail!("updating tray icon failed");
            }
        }
        Ok(())
    }

    fn base(&self, flags: windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            uFlags: flags,
            hIcon: self.small.0,
            ..Default::default()
        };
        copy_wide(&mut data.szTip, &self.tooltip);
        data
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let data = self.base(NIF_ICON);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        }
    }
}

fn append_entry(menu: windows::Win32::UI::WindowsAndMessaging::HMENU, entry: &MenuEntry) {
    unsafe {
        match entry {
            MenuEntry::Label(text) => {
                let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, &HSTRING::from(text.as_str()));
            }
            MenuEntry::Separator => {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            MenuEntry::Item {
                id,
                label,
                checked,
                enabled,
                default,
            } => {
                let mut flags = MF_STRING;
                if *checked {
                    flags |= MF_CHECKED;
                }
                if !*enabled {
                    flags |= MF_GRAYED;
                }
                let _ = AppendMenuW(menu, flags, *id as usize, &HSTRING::from(label.as_str()));
                if *default {
                    let _ = SetMenuDefaultItem(menu, *id, 0);
                }
            }
        }
    }
}

fn copy_wide(dst: &mut [u16], text: &str) {
    let max = dst.len().saturating_sub(1);
    let mut written = 0;
    for (slot, unit) in dst.iter_mut().zip(text.encode_utf16().take(max)) {
        *slot = unit;
        written += 1;
    }
    if let Some(end) = dst.get_mut(written) {
        *end = 0;
    }
}

fn dot_color(state: TrayState) -> crate::art::Color {
    match state {
        TrayState::Recording => palette::RED,
        TrayState::Idle | TrayState::Paused => palette::GREY,
        TrayState::Error => palette::AMBER,
    }
}

fn icon_size(hwnd: HWND, metric: windows::Win32::UI::WindowsAndMessaging::SYSTEM_METRICS_INDEX) -> u32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let size = unsafe { GetSystemMetricsForDpi(metric, if dpi == 0 { 96 } else { dpi }) };
    size.clamp(16, 256) as u32
}

fn render_small(hwnd: HWND, state: TrayState) -> Result<OwnedIcon> {
    let glyph = if taskbar_is_light() { palette::INK } else { palette::PAPER };
    let style = MarkStyle {
        plate: None,
        glyph,
        dot: dot_color(state),
    };
    let size = icon_size(hwnd, SM_CXSMICON);
    from_rgba(&render_mark(size, &style), size)
}

fn render_large(hwnd: HWND) -> Result<OwnedIcon> {
    let style = MarkStyle {
        plate: Some(palette::INK),
        glyph: palette::PAPER,
        dot: palette::RED,
    };
    let size = icon_size(hwnd, SM_CXICON);
    from_rgba(&render_mark(size, &style), size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_wide_truncates_and_terminates() {
        let mut buf = [1u16; 4];
        copy_wide(&mut buf, "abcdef");
        assert_eq!(buf, [97, 98, 99, 0]);
        let mut short = [1u16; 4];
        copy_wide(&mut short, "a");
        assert_eq!(short[..2], [97, 0]);
    }

    #[test]
    fn dot_follows_state() {
        assert_eq!(dot_color(TrayState::Idle), palette::GREY);
        assert_eq!(dot_color(TrayState::Recording), palette::RED);
        assert_eq!(dot_color(TrayState::Paused), palette::GREY);
        assert_eq!(dot_color(TrayState::Error), palette::AMBER);
    }
}
