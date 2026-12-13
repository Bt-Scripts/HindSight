use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, DROPEFFECT_COPY};
use windows::Win32::UI::Shell::DROPFILES;
use windows::core::w;

use super::error::{LibraryError, LibraryResult, WinContext};
use super::fileops::existing_absolute;

const OPEN_ATTEMPTS: u32 = 10;
const OPEN_RETRY_DELAY: Duration = Duration::from_millis(15);
const WIDE_CHARS: i32 = 1;

pub fn dropfiles_bytes(paths: &[&Path]) -> Vec<u8> {
    let header = std::mem::size_of::<DROPFILES>() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&header.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&WIDE_CHARS.to_le_bytes());
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain(std::iter::once(0)) {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub fn copy_file_to_clipboard(owner: HWND, path: &Path) -> LibraryResult<()> {
    let target = existing_absolute(path)?;
    let files = dropfiles_bytes(&[&target]);
    let effect = DROPEFFECT_COPY.0.to_le_bytes();
    let effect_format = unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) };
    if effect_format == 0 {
        return Err(LibraryError::Windows {
            context: "RegisterClipboardFormatW",
            source: windows::core::Error::from_thread(),
        });
    }
    let _open = OpenClipboardGuard::open(owner)?;
    unsafe { EmptyClipboard() }.ctx("EmptyClipboard")?;
    set_data(u32::from(CF_HDROP.0), &files)?;
    set_data(effect_format, &effect)
}

struct OpenClipboardGuard;

impl OpenClipboardGuard {
    fn open(owner: HWND) -> LibraryResult<OpenClipboardGuard> {
        let owner = (!owner.is_invalid()).then_some(owner);
        for _ in 0..OPEN_ATTEMPTS {
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Ok(OpenClipboardGuard);
            }
            thread::sleep(OPEN_RETRY_DELAY);
        }
        Err(LibraryError::ClipboardBusy)
    }
}

impl Drop for OpenClipboardGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

fn set_data(format: u32, bytes: &[u8]) -> LibraryResult<()> {
    let memory = global_copy(bytes)?;
    match unsafe { SetClipboardData(format, Some(HANDLE(memory.0))) } {
        Ok(_) => Ok(()),
        Err(source) => {
            let _ = unsafe { GlobalFree(Some(memory)) };
            Err(LibraryError::Windows {
                context: "SetClipboardData",
                source,
            })
        }
    }
}

fn global_copy(bytes: &[u8]) -> LibraryResult<HGLOBAL> {
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.ctx("GlobalAlloc")?;
    let target = unsafe { GlobalLock(memory) }.cast::<u8>();
    if target.is_null() {
        let _ = unsafe { GlobalFree(Some(memory)) };
        return Err(LibraryError::Windows {
            context: "GlobalLock",
            source: windows::core::Error::from_thread(),
        });
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
        let _ = GlobalUnlock(memory);
    }
    Ok(memory)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn le32(data: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
    }

    #[test]
    fn dropfiles_header_points_at_wide_double_terminated_paths() {
        let bytes = dropfiles_bytes(&[Path::new("C:\\a.mp4")]);
        assert_eq!(le32(&bytes, 0), 20);
        assert_eq!(le32(&bytes, 4), 0);
        assert_eq!(le32(&bytes, 8), 0);
        assert_eq!(le32(&bytes, 12), 0);
        assert_eq!(le32(&bytes, 16), 1);
        let units: Vec<u16> = bytes[20..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_le_bytes(*p))
            .collect();
        let mut expected: Vec<u16> = "C:\\a.mp4".encode_utf16().collect();
        expected.extend([0, 0]);
        assert_eq!(units, expected);
        assert_eq!(bytes.len(), 20 + expected.len() * 2);
    }

    #[test]
    fn multiple_paths_are_separated_by_single_nulls() {
        let bytes = dropfiles_bytes(&[Path::new("A"), Path::new("BC")]);
        let tail: Vec<u16> = bytes[20..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_le_bytes(*p))
            .collect();
        assert_eq!(tail, vec![65, 0, 66, 67, 0, 0]);
    }

    #[test]
    fn header_size_matches_the_win32_struct() {
        assert_eq!(std::mem::size_of::<DROPFILES>(), 20);
    }
}
