use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GopMode {
    Trust,
    Force,
}

#[derive(Debug, Clone)]
pub struct KeyframePolicy {
    gop: u32,
    mode: GopMode,
    inputs_since_key: u32,
    outputs_since_key: Option<u32>,
    force_next: bool,
}

impl KeyframePolicy {
    pub fn new(gop: u32, encoder_honours_gop: bool) -> Self {
        let gop = gop.max(1);
        let mode = if encoder_honours_gop {
            GopMode::Trust
        } else {
            GopMode::Force
        };
        Self {
            gop,
            mode,
            inputs_since_key: 0,
            outputs_since_key: None,
            force_next: mode == GopMode::Force,
        }
    }

    pub fn mode(&self) -> GopMode {
        self.mode
    }

    pub fn restart(&mut self) {
        self.force_next = true;
        self.outputs_since_key = None;
    }

    pub fn on_input(&mut self, caller_force: bool) -> bool {
        let due = self.mode == GopMode::Force && self.inputs_since_key >= self.gop;
        let force = caller_force || self.force_next || due;
        if force {
            self.inputs_since_key = 0;
            self.force_next = false;
        }
        self.inputs_since_key = self.inputs_since_key.saturating_add(1);
        force
    }

    pub fn on_output(&mut self, keyframe: bool) -> bool {
        if keyframe {
            self.outputs_since_key = Some(0);
            return false;
        }
        let Some(count) = self.outputs_since_key.as_mut() else {
            return false;
        };
        *count = count.saturating_add(1);
        if self.mode == GopMode::Trust && *count >= self.gop {
            self.mode = GopMode::Force;
            self.force_next = true;
            return true;
        }
        false
    }
}

#[derive(Debug, Clone, Default)]
pub struct PtsQueue {
    pending: VecDeque<i64>,
}

impl PtsQueue {
    pub fn push(&mut self, pts: i64) {
        self.pending.push_back(pts);
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn resolve(&mut self, sample_time: Option<i64>) -> Option<i64> {
        if let Some(time) = sample_time
            && let Some(index) = self.pending.iter().position(|&p| p == time)
        {
            self.pending.drain(..=index);
            return Some(time);
        }
        self.pending.pop_front().or(sample_time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forced_positions(policy: &mut KeyframePolicy, frames: u32) -> Vec<u32> {
        (0..frames).filter(|_| policy.on_input(false)).collect()
    }

    #[test]
    fn trusted_encoder_is_never_forced_without_request() {
        let mut policy = KeyframePolicy::new(120, true);
        assert!(forced_positions(&mut policy, 600).is_empty());
        assert_eq!(policy.mode(), GopMode::Trust);
    }

    #[test]
    fn force_mode_requests_every_gop_starting_at_zero() {
        let mut policy = KeyframePolicy::new(120, false);
        assert_eq!(
            forced_positions(&mut policy, 600),
            vec![0, 120, 240, 360, 480]
        );
    }

    #[test]
    fn caller_request_restarts_the_cadence() {
        let mut policy = KeyframePolicy::new(10, false);
        let mut forced = Vec::new();
        for i in 0..25 {
            if policy.on_input(i == 5) {
                forced.push(i);
            }
        }
        assert_eq!(forced, vec![0, 5, 15]);
    }

    #[test]
    fn caller_request_passes_through_in_trust_mode() {
        let mut policy = KeyframePolicy::new(120, true);
        assert!(!policy.on_input(false));
        assert!(policy.on_input(true));
    }

    #[test]
    fn regular_keyframes_keep_trust_mode() {
        let mut policy = KeyframePolicy::new(4, true);
        for i in 0..20 {
            assert!(!policy.on_output(i % 4 == 0));
        }
        assert_eq!(policy.mode(), GopMode::Trust);
    }

    #[test]
    fn missing_keyframe_switches_to_force_mode() {
        let mut policy = KeyframePolicy::new(4, true);
        assert!(!policy.on_output(true));
        assert!(!policy.on_output(false));
        assert!(!policy.on_output(false));
        assert!(!policy.on_output(false));
        assert!(policy.on_output(false));
        assert_eq!(policy.mode(), GopMode::Force);
        assert!(policy.on_input(false));
    }

    #[test]
    fn restart_forces_the_next_frame() {
        let mut policy = KeyframePolicy::new(120, true);
        policy.on_input(false);
        policy.restart();
        assert!(policy.on_input(false));
        assert!(!policy.on_input(false));
    }

    #[test]
    fn pts_queue_passes_matching_times_through() {
        let mut queue = PtsQueue::default();
        for pts in [1_000, 2_000, 3_000] {
            queue.push(pts);
        }
        assert_eq!(queue.resolve(Some(1_000)), Some(1_000));
        assert_eq!(queue.resolve(Some(3_000)), Some(3_000));
        assert_eq!(queue.len(), 0);
    }

    #[test]
    fn pts_queue_restores_rewritten_times_in_order() {
        let mut queue = PtsQueue::default();
        queue.push(123_456_789);
        queue.push(123_623_455);
        assert_eq!(queue.resolve(Some(0)), Some(123_456_789));
        assert_eq!(queue.resolve(None), Some(123_623_455));
        assert_eq!(queue.resolve(Some(42)), Some(42));
    }
}
