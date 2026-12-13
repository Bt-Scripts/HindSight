use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Media::MediaFoundation::{
    MF_VERSION, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup,
};
use windows::Win32::System::Com::{CO_MTA_USAGE_COOKIE, CoDecrementMTAUsage, CoIncrementMTAUsage};

use super::error::{EncodeError, WinContext};

struct RuntimeState {
    users: usize,
    mta_cookie: usize,
}

static STATE: Mutex<RuntimeState> = Mutex::new(RuntimeState {
    users: 0,
    mta_cookie: 0,
});

fn lock_state() -> MutexGuard<'static, RuntimeState> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
pub struct MfRuntime {
    _private: (),
}

impl MfRuntime {
    pub fn acquire() -> Result<Self, EncodeError> {
        let mut state = lock_state();
        if state.users == 0 {
            start(&mut state)?;
        }
        state.users += 1;
        Ok(Self { _private: () })
    }

    pub fn users() -> usize {
        lock_state().users
    }
}

impl Clone for MfRuntime {
    fn clone(&self) -> Self {
        lock_state().users += 1;
        Self { _private: () }
    }
}

impl Drop for MfRuntime {
    fn drop(&mut self) {
        let mut state = lock_state();
        state.users = state.users.saturating_sub(1);
        if state.users == 0 {
            stop(&mut state);
        }
    }
}

fn start(state: &mut RuntimeState) -> Result<(), EncodeError> {
    let cookie = unsafe { CoIncrementMTAUsage() }.ctx("CoIncrementMTAUsage")?;
    if let Err(err) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) } {
        release_mta(cookie.0 as usize);
        return Err(EncodeError::from_windows("MFStartup", err));
    }
    state.mta_cookie = cookie.0 as usize;
    Ok(())
}

fn stop(state: &mut RuntimeState) {
    if let Err(err) = unsafe { MFShutdown() } {
        tracing::warn!("MFShutdown failed: {err}");
    }
    release_mta(state.mta_cookie);
    state.mta_cookie = 0;
}

fn release_mta(cookie: usize) {
    if cookie == 0 {
        return;
    }
    let cookie = CO_MTA_USAGE_COOKIE(cookie as *mut core::ffi::c_void);
    if let Err(err) = unsafe { CoDecrementMTAUsage(cookie) } {
        tracing::warn!("CoDecrementMTAUsage failed: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards_are_reference_counted() -> Result<(), EncodeError> {
        let first = MfRuntime::acquire()?;
        let before = MfRuntime::users();
        assert!(before >= 1);
        let second = first.clone();
        let third = MfRuntime::acquire()?;
        assert!(MfRuntime::users() >= before + 2);
        drop(second);
        drop(third);
        assert!(MfRuntime::users() >= before);
        drop(first);
        Ok(())
    }
}
