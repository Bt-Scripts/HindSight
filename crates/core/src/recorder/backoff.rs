use std::time::Duration;

const SCHEDULE_MS: [u64; 3] = [250, 1_000, 2_000];
const STEADY_MS: u64 = 5_000;

pub fn delay_for(attempt: usize) -> Duration {
    Duration::from_millis(SCHEDULE_MS.get(attempt).copied().unwrap_or(STEADY_MS))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Backoff {
    attempt: usize,
}

impl Backoff {
    pub fn next_delay(&mut self) -> Duration {
        let delay = delay_for(self.attempt);
        self.attempt = self.attempt.saturating_add(1);
        delay
    }

    pub fn attempts(&self) -> usize {
        self.attempt
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_ramps_then_settles_at_five_seconds() {
        let mut backoff = Backoff::default();
        let delays: Vec<u64> = (0..6)
            .map(|_| backoff.next_delay().as_millis() as u64)
            .collect();
        assert_eq!(delays, vec![250, 1_000, 2_000, 5_000, 5_000, 5_000]);
        assert_eq!(backoff.attempts(), 6);
    }

    #[test]
    fn reset_starts_over() {
        let mut backoff = Backoff::default();
        backoff.next_delay();
        backoff.next_delay();
        backoff.reset();
        assert_eq!(backoff.next_delay(), Duration::from_millis(250));
    }

    #[test]
    fn huge_attempt_counts_stay_steady() {
        assert_eq!(delay_for(usize::MAX), Duration::from_secs(5));
    }
}
