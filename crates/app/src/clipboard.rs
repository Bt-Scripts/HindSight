use anyhow::{Context, Result};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

pub fn set_text(hwnd: HWND, text: &str) -> Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * size_of::<u16>();
    unsafe {
        OpenClipboard(Some(hwnd)).context("opening clipboard")?;
        let result = fill_clipboard(&wide, bytes);
        let _ = CloseClipboard();
        result
    }
}

unsafe fn fill_clipboard(wide: &[u16], bytes: usize) -> Result<()> {
    unsafe {
        EmptyClipboard().context("clearing clipboard")?;
        let memory: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes).context("allocating clipboard memory")?;
        let target = GlobalLock(memory).cast::<u16>();
        if target.is_null() {
            let _ = GlobalFree(Some(memory));
            anyhow::bail!("locking clipboard memory failed");
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
        let _ = GlobalUnlock(memory);
        if let Err(e) = SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(memory.0))) {
            let _ = GlobalFree(Some(memory));
            return Err(e).context("setting clipboard data");
        }
        Ok(())
    }
}
