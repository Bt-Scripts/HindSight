use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::{PCSTR, w};

const PREFERRED_APP_MODE_ORDINAL: usize = 135;
const FLUSH_MENU_THEMES_ORDINAL: usize = 136;
const FORCE_DARK: i32 = 2;
const FORCE_LIGHT: i32 = 3;

pub fn taskbar_is_light() -> bool {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status == ERROR_SUCCESS && value != 0
}

pub fn apply_menu_theme() {
    type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
    type FlushMenuThemes = unsafe extern "system" fn();
    let mode = if taskbar_is_light() { FORCE_LIGHT } else { FORCE_DARK };
    unsafe {
        let Ok(module) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        if let Some(proc) = GetProcAddress(module, PCSTR(PREFERRED_APP_MODE_ORDINAL as *const u8)) {
            let set_mode: SetPreferredAppMode = std::mem::transmute(proc);
            set_mode(mode);
        }
        if let Some(proc) = GetProcAddress(module, PCSTR(FLUSH_MENU_THEMES_ORDINAL as *const u8)) {
            let flush: FlushMenuThemes = std::mem::transmute(proc);
            flush();
        }
    }
}
