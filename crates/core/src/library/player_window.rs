use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, HTTRANSPARENT, IsWindow,
    MoveWindow, RegisterClassExW, WINDOW_EX_STYLE, WM_NCHITTEST, WNDCLASSEXW, WS_CHILD,
    WS_CLIPSIBLINGS, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use super::error::{LibraryError, LibraryResult, WinContext};

const CLASS_NAME: PCWSTR = w!("HindsightVideoSurface");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

pub struct VideoWindow {
    hwnd: HWND,
}

impl VideoWindow {
    pub fn create(parent: HWND) -> LibraryResult<VideoWindow> {
        if !unsafe { IsWindow(Some(parent)) }.as_bool() {
            return Err(LibraryError::InvalidWindow);
        }
        let instance = module_instance()?;
        register_class(instance)?;
        let initial = client_bounds(parent);
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS_NAME,
                PCWSTR::null(),
                WS_CHILD | WS_CLIPSIBLINGS | WS_VISIBLE,
                initial.x,
                initial.y,
                initial.width,
                initial.height,
                Some(parent),
                None,
                Some(instance),
                None,
            )
        }
        .ctx("CreateWindowExW(video surface)")?;
        Ok(VideoWindow { hwnd })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn move_to(&self, bounds: Bounds) -> LibraryResult<()> {
        unsafe {
            MoveWindow(
                self.hwnd,
                bounds.x,
                bounds.y,
                bounds.width.max(0),
                bounds.height.max(0),
                true,
            )
        }
        .ctx("MoveWindow(video surface)")
    }

    pub fn size(&self) -> (i32, i32) {
        let bounds = client_bounds(self.hwnd);
        (bounds.width, bounds.height)
    }
}

impl Drop for VideoWindow {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

fn module_instance() -> LibraryResult<HINSTANCE> {
    let module = unsafe { GetModuleHandleW(None) }.ctx("GetModuleHandleW")?;
    Ok(HINSTANCE(module.0))
}

fn register_class(instance: HINSTANCE) -> LibraryResult<()> {
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(surface_proc),
        hInstance: instance,
        hbrBackground: HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0),
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } != 0 {
        return Ok(());
    }
    let error = unsafe { GetLastError() };
    if error == ERROR_CLASS_ALREADY_EXISTS {
        Ok(())
    } else {
        Err(LibraryError::Windows {
            context: "RegisterClassExW(video surface)",
            source: windows::core::Error::from_hresult(error.to_hresult()),
        })
    }
}

fn client_bounds(hwnd: HWND) -> Bounds {
    let mut rect = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rect) }.is_err() {
        return Bounds::default();
    }
    Bounds {
        x: 0,
        y: 0,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    }
}

unsafe extern "system" fn surface_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}
