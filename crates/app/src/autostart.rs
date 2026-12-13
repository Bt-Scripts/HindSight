use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
use windows::core::{PCWSTR, w};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("Hindsight");

pub fn set_enabled(enabled: bool) -> Result<()> {
    if enabled { enable() } else { disable() }
}

fn enable() -> Result<()> {
    let exe = std::env::current_exe().context("locating hindsight.exe")?;
    let command = format!("\"{}\"", exe.display());
    let wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = (wide.len() * size_of::<u16>()) as u32;
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE_NAME,
            REG_SZ.0,
            Some(wide.as_ptr().cast()),
            bytes,
        )
    };
    if status != ERROR_SUCCESS {
        bail!("writing the startup entry failed ({})", status.0);
    }
    Ok(())
}

fn disable() -> Result<()> {
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE_NAME) };
    if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
        bail!("removing the startup entry failed ({})", status.0);
    }
    Ok(())
}
