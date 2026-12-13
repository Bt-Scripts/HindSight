use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const FAILURE_WINDOW: Duration = Duration::from_secs(60);
const FAILURE_LIMIT: usize = 5;
const THROTTLE_DELAY: Duration = Duration::from_secs(1);

pub fn tokens_match(expected: &str, provided: &str) -> bool {
    let a = expected.as_bytes();
    let b = provided.as_bytes();
    let mut diff = a.len() ^ b.len();
    for (index, byte) in a.iter().enumerate() {
        let other = b.get(index).copied().unwrap_or(0);
        diff |= usize::from(byte ^ other);
    }
    diff == 0
}

#[derive(Debug, Default)]
pub struct FailureTracker {
    failures: Mutex<VecDeque<Instant>>,
}

impl FailureTracker {
    pub fn record_failure(&self) {
        let mut failures = self.lock();
        let now = Instant::now();
        prune(&mut failures, now);
        failures.push_back(now);
    }

    pub fn handshake_delay(&self) -> Duration {
        let mut failures = self.lock();
        prune(&mut failures, Instant::now());
        if failures.len() >= FAILURE_LIMIT {
            THROTTLE_DELAY
        } else {
            Duration::ZERO
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Instant>> {
        self.failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn prune(failures: &mut VecDeque<Instant>, now: Instant) {
    while let Some(oldest) = failures.front() {
        if now.duration_since(*oldest) > FAILURE_WINDOW {
            failures.pop_front();
        } else {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_tokens_match() {
        assert!(tokens_match("abc123", "abc123"));
    }

    #[test]
    fn different_tokens_do_not_match() {
        assert!(!tokens_match("abc123", "abc124"));
        assert!(!tokens_match("abc123", "abc12"));
        assert!(!tokens_match("abc", "abc\0"));
        assert!(!tokens_match("abc", ""));
    }

    #[test]
    fn no_delay_below_limit() {
        let tracker = FailureTracker::default();
        for _ in 0..FAILURE_LIMIT - 1 {
            tracker.record_failure();
        }
        assert_eq!(tracker.handshake_delay(), Duration::ZERO);
    }

    #[test]
    fn delay_after_limit_reached() {
        let tracker = FailureTracker::default();
        for _ in 0..FAILURE_LIMIT {
            tracker.record_failure();
        }
        assert_eq!(tracker.handshake_delay(), THROTTLE_DELAY);
    }
}
