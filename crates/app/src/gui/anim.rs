use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::tokens::ANIM_MS;
use super::ui::{Id, ScrollId};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AnimKey {
    Hover(Id),
    Knob(Id),
    Scroll(ScrollId),
    Bar(ScrollId),
    Snack,
    Levels,
}

#[derive(Clone, Copy, Debug)]
struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    duration: Duration,
}

impl Tween {
    fn settled(value: f32, now: Instant) -> Self {
        Self { from: value, to: value, start: now, duration: Duration::ZERO }
    }

    fn at(&self, now: Instant) -> f32 {
        let total = self.duration.as_secs_f32();
        if total <= 0.0 {
            return self.to;
        }
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / total).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * ease_out(t)
    }

    fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= self.duration
    }
}

pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

pub fn standard() -> Duration {
    Duration::from_millis(ANIM_MS)
}

pub struct Animator {
    tweens: HashMap<AnimKey, Tween>,
    now: Instant,
    active: bool,
}

impl Animator {
    pub fn new() -> Self {
        Self { tweens: HashMap::new(), now: Instant::now(), active: false }
    }

    pub fn begin(&mut self) {
        self.begin_at(Instant::now());
    }

    pub fn begin_at(&mut self, now: Instant) {
        self.now = now;
        self.active = false;
    }

    pub fn value(&mut self, key: AnimKey, target: f32, duration: Duration) -> f32 {
        let now = self.now;
        let tween = self.tweens.entry(key).or_insert_with(|| Tween::settled(target, now));
        if (tween.to - target).abs() > f32::EPSILON {
            *tween = Tween { from: tween.at(now), to: target, start: now, duration };
        }
        if !tween.done(now) {
            self.active = true;
        }
        tween.at(now)
    }

    pub fn toggle(&mut self, key: AnimKey, on: bool) -> f32 {
        self.value(key, if on { 1.0 } else { 0.0 }, standard())
    }

    pub fn snap(&mut self, key: AnimKey, value: f32) {
        self.tweens.insert(key, Tween::settled(value, self.now));
    }

    pub fn is_active(&self) -> bool {
        self.active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: AnimKey = AnimKey::Snack;

    #[test]
    fn first_value_settles_without_animating() {
        let mut a = Animator::new();
        a.begin();
        assert_eq!(a.toggle(KEY, true), 1.0);
        assert!(!a.is_active());
    }

    #[test]
    fn retarget_animates_and_finishes() {
        let mut a = Animator::new();
        let t0 = Instant::now();
        a.begin_at(t0);
        a.toggle(KEY, false);
        a.begin_at(t0);
        assert_eq!(a.toggle(KEY, true), 0.0);
        assert!(a.is_active());
        a.begin_at(t0 + Duration::from_millis(60));
        let mid = a.toggle(KEY, true);
        assert!(mid > 0.5 && mid < 1.0);
        a.begin_at(t0 + Duration::from_millis(200));
        assert_eq!(a.toggle(KEY, true), 1.0);
        assert!(!a.is_active());
    }

    #[test]
    fn snap_jumps_immediately() {
        let mut a = Animator::new();
        a.begin();
        a.value(KEY, 0.0, standard());
        a.snap(KEY, 40.0);
        assert_eq!(a.value(KEY, 40.0, standard()), 40.0);
        assert!(!a.is_active());
    }

    #[test]
    fn ease_out_is_monotonic_and_bounded() {
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert!(ease_out(0.5) > 0.5);
        assert_eq!(ease_out(2.0), 1.0);
    }
}
