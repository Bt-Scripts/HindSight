use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

use super::clock::ClockReport;
use super::wasapi::RawPacket;

#[derive(Debug, Default)]
pub struct CaptureStats {
    packets: AtomicU64,
    silent_packets: AtomicU64,
    discontinuities: AtomicU64,
    timestamp_errors: AtomicU64,
    frames_sent: AtomicU64,
    inserted_frames: AtomicU64,
    trimmed_frames: AtomicU64,
    duplicated_frames: AtomicU64,
    dropped_frames: AtomicU64,
    reanchors: AtomicU64,
    overflow_blocks: AtomicU64,
    reopens: AtomicU64,
    errors: AtomicU64,
    drift_ticks: AtomicI64,
    mmcss: AtomicBool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureStatsSnapshot {
    pub packets: u64,
    pub silent_packets: u64,
    pub discontinuities: u64,
    pub timestamp_errors: u64,
    pub frames_sent: u64,
    pub inserted_frames: u64,
    pub trimmed_frames: u64,
    pub duplicated_frames: u64,
    pub dropped_frames: u64,
    pub reanchors: u64,
    pub overflow_blocks: u64,
    pub reopens: u64,
    pub errors: u64,
    pub drift_ticks: i64,
    pub mmcss: bool,
}

impl CaptureStatsSnapshot {
    pub fn drift_corrections(&self) -> u64 {
        self.duplicated_frames + self.dropped_frames
    }
}

fn bump(counter: &AtomicU64, by: u64) {
    if by > 0 {
        counter.fetch_add(by, Ordering::Relaxed);
    }
}

impl CaptureStats {
    pub fn record_packet(&self, packet: &RawPacket<'_>) {
        bump(&self.packets, 1);
        bump(&self.silent_packets, u64::from(packet.silent));
        bump(&self.discontinuities, u64::from(packet.discontinuity));
        bump(&self.timestamp_errors, u64::from(packet.timestamp_error));
    }

    pub fn record_clock(&self, report: &ClockReport, drift_ticks: f64) {
        bump(&self.inserted_frames, report.inserted_frames);
        bump(&self.trimmed_frames, report.trimmed_frames);
        bump(&self.duplicated_frames, report.duplicated_frames);
        bump(&self.dropped_frames, report.dropped_frames);
        bump(&self.reanchors, report.reanchors);
        self.drift_ticks
            .store(drift_ticks.round() as i64, Ordering::Relaxed);
    }

    pub fn record_sent(&self, frames: u64) {
        bump(&self.frames_sent, frames);
    }

    pub fn record_overflow(&self) {
        bump(&self.overflow_blocks, 1);
    }

    pub fn record_reopen(&self) {
        bump(&self.reopens, 1);
    }

    pub fn record_error(&self) {
        bump(&self.errors, 1);
    }

    pub fn set_mmcss(&self, registered: bool) {
        self.mmcss.store(registered, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> CaptureStatsSnapshot {
        let get = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        CaptureStatsSnapshot {
            packets: get(&self.packets),
            silent_packets: get(&self.silent_packets),
            discontinuities: get(&self.discontinuities),
            timestamp_errors: get(&self.timestamp_errors),
            frames_sent: get(&self.frames_sent),
            inserted_frames: get(&self.inserted_frames),
            trimmed_frames: get(&self.trimmed_frames),
            duplicated_frames: get(&self.duplicated_frames),
            dropped_frames: get(&self.dropped_frames),
            reanchors: get(&self.reanchors),
            overflow_blocks: get(&self.overflow_blocks),
            reopens: get(&self.reopens),
            errors: get(&self.errors),
            drift_ticks: self.drift_ticks.load(Ordering::Relaxed),
            mmcss: self.mmcss.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_accumulates_counters() {
        let stats = CaptureStats::default();
        let packet = RawPacket {
            data: &[],
            frames: 4,
            qpc: 1,
            silent: true,
            discontinuity: true,
            timestamp_error: false,
        };
        stats.record_packet(&packet);
        stats.record_packet(&packet);
        let report = ClockReport {
            inserted_frames: 48,
            duplicated_frames: 1,
            dropped_frames: 2,
            ..ClockReport::default()
        };
        stats.record_clock(&report, -1_234.4);
        stats.record_sent(480);
        stats.record_overflow();
        let snapshot = stats.snapshot();
        assert_eq!(snapshot.packets, 2);
        assert_eq!(snapshot.silent_packets, 2);
        assert_eq!(snapshot.discontinuities, 2);
        assert_eq!(snapshot.inserted_frames, 48);
        assert_eq!(snapshot.drift_corrections(), 3);
        assert_eq!(snapshot.drift_ticks, -1_234);
        assert_eq!(snapshot.frames_sent, 480);
        assert_eq!(snapshot.overflow_blocks, 1);
    }
}
