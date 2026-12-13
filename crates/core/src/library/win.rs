use std::marker::PhantomData;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HANDLE, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};

use super::error::{LibraryResult, WinContext};

pub struct ComScope {
    owns: bool,
    _not_send: PhantomData<*const ()>,
}

impl ComScope {
    pub fn single_threaded() -> LibraryResult<ComScope> {
        ComScope::enter(COINIT_APARTMENTTHREADED)
    }

    pub fn multi_threaded() -> LibraryResult<ComScope> {
        ComScope::enter(COINIT_MULTITHREADED)
    }

    fn enter(model: COINIT) -> LibraryResult<ComScope> {
        let hr = unsafe { CoInitializeEx(None, model) };
        if hr == RPC_E_CHANGED_MODE {
            return Ok(ComScope {
                owns: false,
                _not_send: PhantomData,
            });
        }
        hr.ok().ctx("CoInitializeEx")?;
        Ok(ComScope {
            owns: true,
            _not_send: PhantomData,
        })
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.owns {
            unsafe { CoUninitialize() };
        }
    }
}

pub struct OwnedHandle(HANDLE);

unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    pub fn new(handle: HANDLE) -> OwnedHandle {
        OwnedHandle(handle)
    }

    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

pub struct Event(OwnedHandle);

impl Event {
    pub fn manual_reset() -> LibraryResult<Event> {
        let handle = unsafe { CreateEventW(None, true, false, None) }.ctx("CreateEventW")?;
        Ok(Event(OwnedHandle::new(handle)))
    }

    pub fn auto_reset() -> LibraryResult<Event> {
        let handle = unsafe { CreateEventW(None, false, false, None) }.ctx("CreateEventW")?;
        Ok(Event(OwnedHandle::new(handle)))
    }

    pub fn raw(&self) -> HANDLE {
        self.0.raw()
    }

    pub fn signal(&self) -> LibraryResult<()> {
        unsafe { SetEvent(self.0.raw()) }.ctx("SetEvent")
    }
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
