use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

use super::error::CaptureError;

pub const TICKS_PER_SECOND: i64 = 10_000_000;

pub fn qpc_to_100ns(counter: i64, frequency: i64) -> i64 {
    if frequency <= 0 {
        return 0;
    }
    (i128::from(counter) * i128::from(TICKS_PER_SECOND) / i128::from(frequency)) as i64
}

#[derive(Clone, Copy, Debug)]
pub struct QpcClock {
    frequency: i64,
}

impl QpcClock {
    pub fn new() -> Result<Self, CaptureError> {
        let mut frequency = 0i64;
        unsafe { QueryPerformanceFrequency(&mut frequency) }
            .map_err(CaptureError::os("QueryPerformanceFrequency"))?;
        if frequency <= 0 {
            return Err(CaptureError::InvalidConfig("QPC frequency is zero"));
        }
        Ok(Self { frequency })
    }

    pub fn now(&self) -> Result<i64, CaptureError> {
        let mut counter = 0i64;
        unsafe { QueryPerformanceCounter(&mut counter) }
            .map_err(CaptureError::os("QueryPerformanceCounter"))?;
        Ok(qpc_to_100ns(counter, self.frequency))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_common_frequencies() {
        assert_eq!(qpc_to_100ns(10_000_000, 10_000_000), 10_000_000);
        assert_eq!(qpc_to_100ns(3_000_000, 3_000_000), TICKS_PER_SECOND);
        assert_eq!(qpc_to_100ns(24_000_000, 24_000_000), TICKS_PER_SECOND);
    }

    #[test]
    fn large_counters_do_not_overflow() {
        let a_year_of_ticks = 24_000_000i64 * 60 * 60 * 24 * 365;
        let t = qpc_to_100ns(a_year_of_ticks, 24_000_000);
        assert_eq!(t, TICKS_PER_SECOND * 60 * 60 * 24 * 365);
    }

    #[test]
    fn zero_frequency_is_harmless() {
        assert_eq!(qpc_to_100ns(123, 0), 0);
    }

    #[test]
    fn clock_is_monotonic() -> Result<(), CaptureError> {
        let clock = QpcClock::new()?;
        let a = clock.now()?;
        let b = clock.now()?;
        assert!(b >= a);
        Ok(())
    }
}
