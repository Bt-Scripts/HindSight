use std::marker::PhantomData;

use windows::Win32::Foundation::{
    CloseHandle, HANDLE, RPC_E_CHANGED_MODE, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, SetEvent,
    WaitForMultipleObjects,
};
use windows::core::w;

use super::error::{AudioResult, WinContext};

pub struct ComApartment {
    owns: bool,
    _not_send: PhantomData<*const ()>,
}

impl ComApartment {
    pub fn enter() -> AudioResult<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            return Ok(Self {
                owns: false,
                _not_send: PhantomData,
            });
        }
        hr.ok().ctx("CoInitializeEx")?;
        Ok(Self {
            owns: true,
            _not_send: PhantomData,
        })
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.owns {
            unsafe { CoUninitialize() };
        }
    }
}

pub struct Event(HANDLE);

unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    pub fn auto_reset() -> AudioResult<Self> {
        Self::create(false)
    }

    pub fn manual_reset() -> AudioResult<Self> {
        Self::create(true)
    }

    fn create(manual: bool) -> AudioResult<Self> {
        let handle = unsafe { CreateEventW(None, manual, false, None) }.ctx("CreateEventW")?;
        Ok(Self(handle))
    }

    pub fn handle(&self) -> HANDLE {
        self.0
    }

    pub fn signal(&self) -> AudioResult<()> {
        unsafe { SetEvent(self.0) }.ctx("SetEvent")
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        if let Err(error) = unsafe { CloseHandle(self.0) } {
            debug_assert!(false, "CloseHandle failed: {error}");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    Signaled(usize),
    Timeout,
    Failed,
}

pub fn wait_any(handles: &[HANDLE], timeout_ms: u32) -> Wake {
    let wait = unsafe { WaitForMultipleObjects(handles, false, timeout_ms) };
    if wait == WAIT_TIMEOUT {
        return Wake::Timeout;
    }
    let WAIT_EVENT(code) = wait;
    let index = code.wrapping_sub(WAIT_OBJECT_0.0) as usize;
    if index < handles.len() {
        Wake::Signaled(index)
    } else {
        Wake::Failed
    }
}

pub struct Mmcss(Option<HANDLE>);

impl Mmcss {
    pub fn register_audio() -> Self {
        let mut index = 0u32;
        let handle = unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut index) }.ok();
        Self(handle)
    }

    pub fn is_registered(&self) -> bool {
        self.0.is_some()
    }
}

impl Drop for Mmcss {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            let reverted = unsafe { AvRevertMmThreadCharacteristics(handle) };
            debug_assert!(reverted.is_ok(), "AvRevertMmThreadCharacteristics failed");
        }
    }
}
