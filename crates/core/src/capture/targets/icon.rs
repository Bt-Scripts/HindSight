use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::{
    DI_FLAGS, DI_MASK, DI_NORMAL, DestroyIcon, DrawIconEx, GCLP_HICON, GCLP_HICONSM,
    GetClassLongPtrW, HICON, ICON_BIG, ICON_SMALL2, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SendMessageTimeoutW, WM_GETICON,
};
use windows::core::HSTRING;

use super::IconBitmap;

pub const ICON_SIZE: u32 = 32;
const PIXELS: usize = (ICON_SIZE * ICON_SIZE) as usize;
const MESSAGE_TIMEOUT_MS: u32 = 25;
const OPAQUE: u32 = 0xFF00_0000;
const WHITE: u32 = 0xFFFF_FFFF;

#[derive(Default)]
pub struct IconCache {
    files: HashMap<PathBuf, Option<IconBitmap>>,
}

impl IconCache {
    pub fn icon_for(
        &mut self,
        hwnd: HWND,
        sent: Option<HICON>,
        exe_path: &Path,
    ) -> Option<IconBitmap> {
        let window = sent.or_else(|| class_icon(hwnd));
        if let Some(icon) = window.and_then(icon_bitmap) {
            return Some(icon);
        }
        self.files
            .entry(exe_path.to_path_buf())
            .or_insert_with(|| file_icon(exe_path))
            .clone()
    }
}

pub fn message_icons(windows: &[HWND]) -> Vec<Option<HICON>> {
    let raw: Vec<isize> = windows.iter().map(|hwnd| hwnd.0 as isize).collect();
    let found: Vec<Option<isize>> = std::thread::scope(|scope| {
        let workers: Vec<_> = raw
            .iter()
            .map(|&hwnd| scope.spawn(move || sent_icon(HWND(hwnd as *mut c_void))))
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().ok().flatten())
            .collect()
    });
    found
        .into_iter()
        .map(|icon| icon.map(|raw| HICON(raw as *mut c_void)))
        .collect()
}

fn sent_icon(hwnd: HWND) -> Option<isize> {
    message_icon(hwnd, ICON_BIG)
        .or_else(|| message_icon(hwnd, ICON_SMALL2))
        .map(|icon| icon.0 as isize)
}

fn message_icon(hwnd: HWND, kind: u32) -> Option<HICON> {
    let mut result = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_GETICON,
            WPARAM(kind as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            MESSAGE_TIMEOUT_MS,
            Some(&mut result),
        )
    };
    (sent.0 != 0 && result != 0).then_some(HICON(result as *mut c_void))
}

fn class_icon(hwnd: HWND) -> Option<HICON> {
    [GCLP_HICON, GCLP_HICONSM]
        .into_iter()
        .map(|index| unsafe { GetClassLongPtrW(hwnd, index) })
        .find(|&raw| raw != 0)
        .map(|raw| HICON(raw as *mut c_void))
}

struct ComScope(bool);

impl ComScope {
    fn enter() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn file_icon(path: &Path) -> Option<IconBitmap> {
    let _com = ComScope::enter();
    let mut info = SHFILEINFOW::default();
    let found = unsafe {
        SHGetFileInfoW(
            &HSTRING::from(path),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if found == 0 || info.hIcon.is_invalid() {
        return None;
    }
    let bitmap = icon_bitmap(info.hIcon);
    let _ = unsafe { DestroyIcon(info.hIcon) };
    bitmap
}

pub fn icon_bitmap(icon: HICON) -> Option<IconBitmap> {
    let color = render(icon, DI_NORMAL, 0)?;
    let pixels = if has_alpha(&color) {
        color
    } else {
        apply_mask(&color, &render(icon, DI_MASK, WHITE)?)
    };
    Some(IconBitmap {
        width: ICON_SIZE,
        height: ICON_SIZE,
        bgra: pixels
            .iter()
            .flat_map(|p| p.to_le_bytes())
            .collect::<Arc<[u8]>>(),
    })
}

pub fn has_alpha(pixels: &[u32]) -> bool {
    pixels.iter().any(|p| p & OPAQUE != 0)
}

pub fn apply_mask(color: &[u32], mask: &[u32]) -> Vec<u32> {
    color
        .iter()
        .zip(mask)
        .map(|(&c, &m)| if m & 0x00FF_FFFF == 0 { c | OPAQUE } else { 0 })
        .collect()
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u32,
}

impl Dib {
    fn new() -> Option<Self> {
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return None;
        }
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap =
            unsafe { CreateDIBSection(Some(dc), &dib_info(), DIB_RGB_COLORS, &mut bits, None, 0) };
        let bitmap = match bitmap {
            Ok(bitmap) if !bits.is_null() => bitmap,
            _ => {
                let _ = unsafe { DeleteDC(dc) };
                return None;
            }
        };
        let previous = unsafe { SelectObject(dc, bitmap.into()) };
        Some(Self {
            dc,
            bitmap,
            previous,
            bits: bits.cast(),
        })
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, PIXELS) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn dib_info() -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ICON_SIZE as i32,
            biHeight: -(ICON_SIZE as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn render(icon: HICON, flags: DI_FLAGS, fill: u32) -> Option<Vec<u32>> {
    let mut dib = Dib::new()?;
    dib.pixels().fill(fill);
    let size = ICON_SIZE as i32;
    unsafe { DrawIconEx(dib.dc, 0, 0, icon, size, size, 0, None, flags) }.ok()?;
    let _ = unsafe { GdiFlush() };
    Some(dib.pixels().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{IDI_APPLICATION, LoadIconW};

    #[test]
    fn mask_marks_black_pixels_opaque() {
        let color = [0x0012_3456, 0x00AB_CDEF, 0x0000_0000];
        let mask = [0x0000_0000, 0x00FF_FFFF, 0xFFFF_FFFF];
        assert_eq!(apply_mask(&color, &mask), vec![0xFF12_3456, 0, 0]);
    }

    #[test]
    fn alpha_detection_needs_a_nonzero_alpha_byte() {
        assert!(!has_alpha(&[0x00FF_FFFF, 0]));
        assert!(has_alpha(&[0, 0x0100_0000]));
    }

    #[test]
    fn stock_icon_converts_to_32x32_bgra() {
        let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
        let bitmap = icon_bitmap(icon).unwrap_or(IconBitmap {
            width: 0,
            height: 0,
            bgra: Arc::from(Vec::new()),
        });
        assert_eq!((bitmap.width, bitmap.height), (ICON_SIZE, ICON_SIZE));
        assert_eq!(bitmap.bgra.len(), PIXELS * 4);
        assert!(bitmap.bgra.chunks(4).any(|px| px[3] == 0xFF));
    }
}
