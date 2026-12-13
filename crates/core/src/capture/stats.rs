use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use super::schedule::TickPlan;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PacerStatus {
    #[default]
    Starting,
    Running,
    CaptureClosed,
    DeviceLost,
    Failed,
    Stopped,
}

impl PacerStatus {
    const ALL: [PacerStatus; 6] = [
        PacerStatus::Starting,
        PacerStatus::Running,
        PacerStatus::CaptureClosed,
        PacerStatus::DeviceLost,
        PacerStatus::Failed,
        PacerStatus::Stopped,
    ];

    fn as_u8(self) -> u8 {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0) as u8
    }

    fn from_u8(value: u8) -> Self {
        Self::ALL
            .get(usize::from(value))
            .copied()
            .unwrap_or(PacerStatus::Failed)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PacerStats {
    pub delivered: u64,
    pub repeated: u64,
    pub dropped: u64,
    pub late_ticks: u64,
    pub skipped_slots: u64,
    pub pool_exhausted: u64,
    pub captured: u64,
    pub capture_errors: u64,
    pub status: PacerStatus,
}

#[derive(Default)]
pub struct PacerCounters {
    delivered: AtomicU64,
    repeated: AtomicU64,
    dropped: AtomicU64,
    late_ticks: AtomicU64,
    skipped_slots: AtomicU64,
    pool_exhausted: AtomicU64,
    status: AtomicU8,
}

impl PacerCounters {
    pub fn record_plan(&self, plan: &TickPlan) {
        if plan.late {
            self.late_ticks.fetch_add(1, Ordering::Relaxed);
        }
        if plan.skipped > 0 {
            self.skipped_slots
                .fetch_add(plan.skipped, Ordering::Relaxed);
        }
    }

    pub fn record_delivered(&self, repeated: bool) {
        self.delivered.fetch_add(1, Ordering::Relaxed);
        if repeated {
            self.repeated.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn record_dropped(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_pool_exhausted(&self) {
        self.pool_exhausted.fetch_add(1, Ordering::Relaxed);
        self.record_dropped();
    }

    pub fn set_status(&self, status: PacerStatus) {
        self.status.store(status.as_u8(), Ordering::Release);
    }

    pub fn status(&self) -> PacerStatus {
        PacerStatus::from_u8(self.status.load(Ordering::Acquire))
    }

    pub fn snapshot(&self, captured: u64, capture_errors: u64) -> PacerStats {
        PacerStats {
            delivered: self.delivered.load(Ordering::Relaxed),
            repeated: self.repeated.load(Ordering::Relaxed),
            dropped: self.dropped.load(Ordering::Relaxed),
            late_ticks: self.late_ticks.load(Ordering::Relaxed),
            skipped_slots: self.skipped_slots.load(Ordering::Relaxed),
            pool_exhausted: self.pool_exhausted.load(Ordering::Relaxed),
            captured,
            capture_errors,
            status: self.status(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_accumulate() {
        let c = PacerCounters::default();
        c.record_delivered(false);
        c.record_delivered(true);
        c.record_dropped();
        c.record_pool_exhausted();
        c.record_plan(&TickPlan {
            slot: 9,
            skipped: 3,
            late: true,
        });
        let s = c.snapshot(5, 1);
        assert_eq!((s.delivered, s.repeated, s.dropped), (2, 1, 2));
        assert_eq!((s.late_ticks, s.skipped_slots, s.pool_exhausted), (1, 3, 1));
        assert_eq!((s.captured, s.capture_errors), (5, 1));
    }

    #[test]
    fn status_round_trips() {
        let c = PacerCounters::default();
        assert_eq!(c.status(), PacerStatus::Starting);
        for status in PacerStatus::ALL {
            c.set_status(status);
            assert_eq!(c.status(), status);
        }
    }
}
