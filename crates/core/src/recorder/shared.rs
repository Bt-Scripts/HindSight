use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::buffer_state::BufferState;
use super::config::RecorderConfig;
use super::status::{RecorderStatus, StateCell};
use crate::buffer::retention::PinSet;
use crate::capture::{CaptureTarget, PacerStats};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EncoderLabel {
    pub name: String,
    pub hardware: bool,
}

#[derive(Default)]
pub struct VideoCounters {
    base: [AtomicU64; 3],
    live: [AtomicU64; 3],
    writer_dropped: AtomicU64,
}

impl VideoCounters {
    pub fn publish(&self, stats: &PacerStats) {
        for (slot, value) in self.live.iter().zip(values(stats)) {
            slot.store(value, Ordering::Relaxed);
        }
    }

    pub fn retire(&self, stats: &PacerStats) {
        for ((base, live), value) in self.base.iter().zip(&self.live).zip(values(stats)) {
            base.fetch_add(value, Ordering::Relaxed);
            live.store(0, Ordering::Relaxed);
        }
    }

    pub fn record_writer_drop(&self) {
        self.writer_dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub fn totals(&self) -> (u64, u64, u64) {
        let sum =
            |i: usize| self.base[i].load(Ordering::Relaxed) + self.live[i].load(Ordering::Relaxed);
        let dropped = sum(2) + self.writer_dropped.load(Ordering::Relaxed);
        (sum(0), sum(1), dropped)
    }
}

fn values(stats: &PacerStats) -> [u64; 3] {
    [stats.delivered, stats.repeated, stats.dropped]
}

#[derive(Default)]
pub struct AudioHealth {
    error: Mutex<Option<String>>,
    dropped: AtomicU64,
}

impl AudioHealth {
    pub fn report(&self, message: String) {
        tracing::warn!("{message}");
        *lock(&self.error) = Some(message);
    }

    pub fn error(&self) -> Option<String> {
        lock(&self.error).clone()
    }

    pub fn record_drop(&self) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

pub struct Shared {
    pub config: RecorderConfig,
    pub buffer: Mutex<BufferState>,
    pub pins: PinSet,
    pub state: StateCell,
    pub counters: VideoCounters,
    pub audio: std::sync::Arc<AudioHealth>,
    pub audio_labels: Vec<String>,
    pub epoch: AtomicU32,
    pub saves: AtomicUsize,
    running: AtomicBool,
    encoder: Mutex<EncoderLabel>,
    target: Mutex<CaptureTarget>,
    target_label: Mutex<String>,
}

impl Shared {
    pub fn new(
        config: RecorderConfig,
        buffer: BufferState,
        audio: std::sync::Arc<AudioHealth>,
        audio_labels: Vec<String>,
    ) -> Shared {
        let target = Mutex::new(config.target.clone());
        Shared {
            config,
            buffer: Mutex::new(buffer),
            pins: PinSet::new(),
            state: StateCell::default(),
            counters: VideoCounters::default(),
            audio,
            audio_labels,
            epoch: AtomicU32::new(0),
            saves: AtomicUsize::new(0),
            running: AtomicBool::new(true),
            encoder: Mutex::new(EncoderLabel::default()),
            target,
            target_label: Mutex::new(String::new()),
        }
    }

    pub fn buffer(&self) -> MutexGuard<'_, BufferState> {
        lock(&self.buffer)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn mark_stopped(&self) {
        self.running.store(false, Ordering::Release);
    }

    pub fn set_encoder(&self, label: EncoderLabel) {
        *lock(&self.encoder) = label;
    }

    pub fn target(&self) -> CaptureTarget {
        lock(&self.target).clone()
    }

    pub fn set_target(&self, target: CaptureTarget) {
        *lock(&self.target) = target;
    }

    pub fn set_target_label(&self, label: String) {
        *lock(&self.target_label) = label;
    }

    pub fn status(&self) -> RecorderStatus {
        let machine = self.state.snapshot();
        let state = machine.state();
        let waiting = machine.waiting_for().is_some();
        let (seconds, bytes) = {
            let buffer = self.buffer();
            (buffer.recorded_seconds(), buffer.bytes())
        };
        let (delivered, repeated, dropped) = self.counters.totals();
        let encoder = lock(&self.encoder).clone();
        RecorderStatus {
            state,
            encoder_name: encoder.name,
            hardware: encoder.hardware,
            fps: self.config.fps,
            delivered,
            repeated,
            dropped,
            buffer_seconds_available: seconds,
            recorded_seconds: seconds,
            buffer_bytes: bytes,
            epoch: self.epoch.load(Ordering::Acquire),
            audio_tracks: self.audio_labels.clone(),
            audio_error: self.audio.error(),
            audio_dropped: self.audio.dropped(),
            target_label: lock(&self.target_label).clone(),
            waiting,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(delivered: u64, repeated: u64, dropped: u64) -> PacerStats {
        PacerStats {
            delivered,
            repeated,
            dropped,
            ..PacerStats::default()
        }
    }

    #[test]
    fn counters_fold_retired_pacers_into_totals() {
        let counters = VideoCounters::default();
        counters.publish(&stats(10, 2, 1));
        assert_eq!(counters.totals(), (10, 2, 1));
        counters.retire(&stats(12, 3, 1));
        assert_eq!(counters.totals(), (12, 3, 1));
        counters.publish(&stats(5, 0, 0));
        counters.record_writer_drop();
        assert_eq!(counters.totals(), (17, 3, 2));
    }

    #[test]
    fn audio_health_keeps_the_last_error() {
        let health = AudioHealth::default();
        assert_eq!(health.error(), None);
        health.report("a".into());
        health.report("b".into());
        health.record_drop();
        assert_eq!((health.error(), health.dropped()), (Some("b".into()), 1));
    }
}
