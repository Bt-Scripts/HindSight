use super::clock::TICKS_PER_SECOND;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameGrid {
    base: i64,
    fps: u32,
}

impl FrameGrid {
    pub fn new(base: i64, fps: u32) -> Self {
        Self {
            base,
            fps: fps.max(1),
        }
    }

    pub fn base(&self) -> i64 {
        self.base
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn period(&self) -> i64 {
        TICKS_PER_SECOND / i64::from(self.fps)
    }

    pub fn slot_time(&self, slot: u64) -> i64 {
        let offset = i128::from(slot) * i128::from(TICKS_PER_SECOND) / i128::from(self.fps);
        self.base + offset as i64
    }

    pub fn slot_at(&self, time: i64) -> u64 {
        if time <= self.base {
            return 0;
        }
        let elapsed = i128::from(time - self.base);
        let mut slot = (elapsed * i128::from(self.fps) / i128::from(TICKS_PER_SECOND)) as u64;
        if self.slot_time(slot + 1) <= time {
            slot += 1;
        }
        while slot > 0 && self.slot_time(slot) > time {
            slot -= 1;
        }
        slot
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickPlan {
    pub slot: u64,
    pub skipped: u64,
    pub late: bool,
}

pub fn wake_time(grid: &FrameGrid, slot: u64, grace: i64) -> i64 {
    grid.slot_time(slot) + grace
}

pub fn plan_tick(grid: &FrameGrid, next_slot: u64, now: i64, grace: i64) -> TickPlan {
    let due = grid.slot_at(now - grace);
    let slot = due.max(next_slot);
    let skipped = slot - next_slot;
    let lateness = now - wake_time(grid, slot, grace);
    TickPlan {
        slot,
        skipped,
        late: skipped > 0 || lateness > grid.period() / 2,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameChoice {
    Fresh,
    Repeat,
    Wait,
}

pub fn choose_frame(
    latest_seq: Option<u64>,
    sent_seq: Option<u64>,
    has_previous: bool,
) -> FrameChoice {
    match latest_seq {
        Some(seq) if Some(seq) != sent_seq => FrameChoice::Fresh,
        _ if has_previous => FrameChoice::Repeat,
        _ => FrameChoice::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: i64 = 5_000_000_000;

    fn grid60() -> FrameGrid {
        FrameGrid::new(BASE, 60)
    }

    #[test]
    fn slot_times_follow_exact_grid_without_drift() {
        let g = grid60();
        assert_eq!(g.slot_time(0), BASE);
        assert_eq!(g.slot_time(1), BASE + 166_666);
        assert_eq!(g.slot_time(3), BASE + 500_000);
        assert_eq!(g.slot_time(60), BASE + TICKS_PER_SECOND);
        assert_eq!(g.slot_time(60 * 3600), BASE + 3600 * TICKS_PER_SECOND);
    }

    #[test]
    fn slot_at_inverts_slot_time() {
        for fps in [24, 30, 50, 60, 120, 144] {
            let g = FrameGrid::new(BASE, fps);
            for slot in 0..500u64 {
                let t = g.slot_time(slot);
                assert_eq!(g.slot_at(t), slot, "fps {fps} slot {slot}");
                assert_eq!(
                    g.slot_at(g.slot_time(slot + 1) - 1),
                    slot,
                    "fps {fps} slot {slot}"
                );
            }
        }
    }

    #[test]
    fn slot_at_before_base_is_zero() {
        assert_eq!(grid60().slot_at(BASE - 1_000_000), 0);
    }

    #[test]
    fn on_time_tick_emits_next_slot() {
        let g = grid60();
        let grace = g.period() / 2;
        let now = wake_time(&g, 10, grace) + 2_000;
        let plan = plan_tick(&g, 10, now, grace);
        assert_eq!(
            plan,
            TickPlan {
                slot: 10,
                skipped: 0,
                late: false
            }
        );
    }

    #[test]
    fn early_wake_still_emits_next_slot() {
        let g = grid60();
        let grace = g.period() / 2;
        let now = wake_time(&g, 10, grace) - 5_000;
        assert_eq!(plan_tick(&g, 10, now, grace).slot, 10);
    }

    #[test]
    fn stall_catches_up_with_one_frame_not_a_burst() {
        let g = grid60();
        let grace = g.period() / 2;
        let now = wake_time(&g, 10, grace) + 5 * g.period() + 1_000;
        let plan = plan_tick(&g, 10, now, grace);
        assert_eq!(plan.slot, 15);
        assert_eq!(plan.skipped, 5);
        assert!(plan.late);
        let follow = plan_tick(&g, plan.slot + 1, wake_time(&g, 16, grace), grace);
        assert_eq!(follow.slot, 16);
        assert_eq!(follow.skipped, 0);
        assert!(!follow.late);
    }

    #[test]
    fn slightly_late_tick_is_flagged_without_skipping() {
        let g = grid60();
        let grace = g.period() / 2;
        let now = wake_time(&g, 4, grace) + g.period() * 3 / 4;
        let plan = plan_tick(&g, 4, now, grace);
        assert_eq!(plan.slot, 4);
        assert_eq!(plan.skipped, 0);
        assert!(plan.late);
    }

    #[test]
    fn choose_fresh_when_sequence_changes() {
        assert_eq!(choose_frame(Some(3), Some(2), true), FrameChoice::Fresh);
        assert_eq!(choose_frame(Some(1), None, false), FrameChoice::Fresh);
    }

    #[test]
    fn choose_repeat_on_static_screen() {
        assert_eq!(choose_frame(Some(2), Some(2), true), FrameChoice::Repeat);
    }

    #[test]
    fn wait_until_first_frame() {
        assert_eq!(choose_frame(None, None, false), FrameChoice::Wait);
        assert_eq!(choose_frame(Some(2), Some(2), false), FrameChoice::Wait);
    }

    #[test]
    fn zero_fps_is_clamped() {
        let g = FrameGrid::new(0, 0);
        assert_eq!(g.fps(), 1);
        assert_eq!(g.period(), TICKS_PER_SECOND);
    }
}
