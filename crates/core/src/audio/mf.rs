use std::sync::{Mutex, MutexGuard};

use windows::Win32::Media::MediaFoundation::{
    MF_VERSION, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup,
};

use super::error::{AudioResult, WinContext};

static REFS: Mutex<usize> = Mutex::new(0);

fn refs() -> MutexGuard<'static, usize> {
    REFS.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug)]
pub struct MfRuntime {
    _private: (),
}

impl MfRuntime {
    pub fn acquire() -> AudioResult<Self> {
        let mut count = refs();
        if *count == 0 {
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) }.ctx("MFStartup")?;
        }
        *count += 1;
        Ok(Self { _private: () })
    }

    pub fn active_refs() -> usize {
        *refs()
    }
}

impl Clone for MfRuntime {
    fn clone(&self) -> Self {
        *refs() += 1;
        Self { _private: () }
    }
}

impl Drop for MfRuntime {
    fn drop(&mut self) {
        let mut count = refs();
        *count = count.saturating_sub(1);
        if *count == 0 {
            let _ = unsafe { MFShutdown() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards_keep_runtime_alive() {
        let first = MfRuntime::acquire().unwrap();
        let second = first.clone();
        assert!(MfRuntime::active_refs() >= 2);
        drop(first);
        assert!(MfRuntime::active_refs() >= 1);
        drop(second);
    }
}
