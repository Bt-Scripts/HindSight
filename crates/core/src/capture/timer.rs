use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
    TIMER_ALL_ACCESS, WaitForSingleObject,
};
use windows::core::PCWSTR;

use super::error::CaptureError;

const MAX_WAIT_MS: u32 = 1_000;

pub struct WaitableTimer {
    handle: HANDLE,
    high_resolution: bool,
}

impl WaitableTimer {
    pub fn new() -> Result<Self, CaptureError> {
        match create_timer(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION) {
            Ok(handle) => Ok(Self {
                handle,
                high_resolution: true,
            }),
            Err(_) => Ok(Self {
                handle: create_timer(0)?,
                high_resolution: false,
            }),
        }
    }

    pub fn is_high_resolution(&self) -> bool {
        self.high_resolution
    }

    pub fn sleep_100ns(&self, duration: i64) -> Result<(), CaptureError> {
        if duration <= 0 {
            return Ok(());
        }
        let due = -duration;
        unsafe { SetWaitableTimer(self.handle, &due, 0, None, None, false) }
            .map_err(CaptureError::os("SetWaitableTimer"))?;
        let result = unsafe { WaitForSingleObject(self.handle, MAX_WAIT_MS) };
        if result == WAIT_FAILED {
            return Err(CaptureError::Os {
                context: "WaitForSingleObject",
                source: windows::core::Error::from_thread(),
            });
        }
        Ok(())
    }
}

impl Drop for WaitableTimer {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

fn create_timer(flags: u32) -> Result<HANDLE, CaptureError> {
    unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), flags, TIMER_ALL_ACCESS.0) }
        .map_err(CaptureError::os("CreateWaitableTimerExW"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn sleeps_roughly_the_requested_time() -> Result<(), CaptureError> {
        let timer = WaitableTimer::new()?;
        let start = Instant::now();
        timer.sleep_100ns(20_000)?;
        let elapsed = start.elapsed();
        assert!(elapsed >= Duration::from_micros(1_500), "{elapsed:?}");
        assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
        Ok(())
    }

    #[test]
    fn non_positive_duration_returns_immediately() -> Result<(), CaptureError> {
        let timer = WaitableTimer::new()?;
        timer.sleep_100ns(0)?;
        timer.sleep_100ns(-10)?;
        Ok(())
    }
}
