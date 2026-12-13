use anyhow::{Result, bail};
use std::path::Path;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

fn shell_open(file: &HSTRING, params: Option<&HSTRING>) -> bool {
    let params = params.map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr()));
    let result = unsafe { ShellExecuteW(None, w!("open"), file, params, PCWSTR::null(), SW_SHOWNORMAL) };
    result.0 as isize > 32
}

pub fn open_path(path: &Path) -> Result<()> {
    if shell_open(&HSTRING::from(path), None) {
        Ok(())
    } else {
        bail!("shell could not open {}", path.display())
    }
}

pub fn open_in_editor(path: &Path) -> Result<()> {
    if open_path(path).is_ok() {
        return Ok(());
    }
    let quoted = HSTRING::from(format!("\"{}\"", path.display()));
    if shell_open(&HSTRING::from("notepad.exe"), Some(&quoted)) {
        Ok(())
    } else {
        bail!("could not open {} in an editor", path.display())
    }
}

pub fn reveal(path: &Path) -> Result<()> {
    let params = HSTRING::from(format!("/select,\"{}\"", path.display()));
    if shell_open(&HSTRING::from("explorer.exe"), Some(&params)) {
        Ok(())
    } else {
        bail!("could not show {} in Explorer", path.display())
    }
}
