use super::{PcmBlock, SAMPLE_RATE, TICKS_PER_SECOND};

const CHANNELS: usize = 2;
const FRAME_TICKS: f64 = TICKS_PER_SECOND as f64 / SAMPLE_RATE as f64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockConfig {
    pub gap_threshold: i64,
    pub reanchor_threshold: i64,
    pub max_gap_fill: i64,
    pub slip_deadband: f64,
    pub slip_interval_frames: u64,
    pub smoothing: f64,
}

impl Default for ClockConfig {
    fn default() -> Self {
        Self {
            gap_threshold: 20_000,
            reanchor_threshold: 200_000,
            max_gap_fill: 30 * TICKS_PER_SECOND,
            slip_deadband: 5_000.0,
            slip_interval_frames: 2_400,
            smoothing: 1.0 / 32.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClockReport {
    pub inserted_frames: u64,
    pub trimmed_frames: u64,
    pub duplicated_frames: u64,
    pub dropped_frames: u64,
    pub reanchors: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct ClockPacket<'a> {
    pub pts: i64,
    pub samples: &'a [i16],
    pub discontinuity: bool,
    pub timestamp_error: bool,
}

#[derive(Clone, Debug)]
pub struct SampleClock {
    config: ClockConfig,
    anchor: Option<i64>,
    emitted: u64,
    drift: f64,
    since_slip: u64,
    trimming: bool,
}

enum Correction {
    None,
    Fill(usize),
    Trim(usize),
    Restart,
}

impl SampleClock {
    pub fn new(config: ClockConfig) -> Self {
        Self {
            config,
            anchor: None,
            emitted: 0,
            drift: 0.0,
            since_slip: 0,
            trimming: false,
        }
    }

    pub fn smoothed_drift_ticks(&self) -> f64 {
        self.drift
    }

    pub fn next_pts(&self) -> Option<i64> {
        self.anchor
            .map(|anchor| anchor + frames_to_ticks(self.emitted))
    }

    pub fn push(&mut self, packet: ClockPacket<'_>) -> (Option<PcmBlock>, ClockReport) {
        let mut report = ClockReport::default();
        let Some(expected) = self.next_pts() else {
            self.restart(packet.pts);
            return (self.emit(packet.samples.to_vec()), report);
        };
        let diff = if packet.timestamp_error {
            0
        } else {
            packet.pts - expected
        };
        let correction = self.classify(diff, packet.discontinuity);
        if !matches!(correction, Correction::Trim(_)) {
            self.trimming = false;
        }
        let samples = match correction {
            Correction::Restart => {
                report.reanchors = 1;
                self.restart(packet.pts);
                packet.samples.to_vec()
            }
            Correction::Fill(frames) => {
                report.inserted_frames = frames as u64;
                self.drift = 0.0;
                let mut samples = vec![0i16; frames * CHANNELS];
                samples.extend_from_slice(packet.samples);
                samples
            }
            Correction::Trim(frames) => {
                let available = packet.samples.len() / CHANNELS;
                report.trimmed_frames = frames.min(available) as u64;
                report.reanchors = u64::from(!self.trimming);
                self.trimming = frames >= available;
                self.drift = 0.0;
                packet.samples[frames.min(available) * CHANNELS..].to_vec()
            }
            Correction::None => {
                self.drift += self.config.smoothing * (diff as f64 - self.drift);
                self.slip(packet.samples, &mut report)
            }
        };
        (self.emit(samples), report)
    }

    fn classify(&self, diff: i64, discontinuity: bool) -> Correction {
        let config = &self.config;
        if diff > config.max_gap_fill {
            return Correction::Restart;
        }
        if diff > config.gap_threshold || (discontinuity && diff > 0) {
            return Correction::Fill(ticks_to_frames(diff));
        }
        let overlapping = self.trimming && diff < 0;
        if overlapping
            || diff < -config.reanchor_threshold
            || (discontinuity && diff < -config.gap_threshold)
        {
            return Correction::Trim(ticks_to_frames(-diff));
        }
        Correction::None
    }

    fn restart(&mut self, pts: i64) {
        self.anchor = Some(pts);
        self.emitted = 0;
        self.drift = 0.0;
        self.since_slip = 0;
        self.trimming = false;
    }

    fn emit(&mut self, samples: Vec<i16>) -> Option<PcmBlock> {
        let pts = self.next_pts()?;
        if samples.is_empty() {
            return None;
        }
        self.emitted += (samples.len() / CHANNELS) as u64;
        Some(PcmBlock { pts, samples })
    }

    fn slip(&mut self, samples: &[i16], report: &mut ClockReport) -> Vec<i16> {
        let frames = (samples.len() / CHANNELS) as u64;
        let due_in = self
            .config
            .slip_interval_frames
            .saturating_sub(self.since_slip);
        if frames == 0 || due_in >= frames || self.drift.abs() <= self.config.slip_deadband {
            self.since_slip += frames;
            return samples.to_vec();
        }
        let at = due_in as usize * CHANNELS;
        let mut out = Vec::with_capacity(samples.len() + CHANNELS);
        out.extend_from_slice(&samples[..at]);
        if self.drift > 0.0 {
            out.extend_from_slice(&samples[at..at + CHANNELS]);
            out.extend_from_slice(&samples[at..]);
            report.duplicated_frames = 1;
            self.drift -= FRAME_TICKS;
        } else {
            out.extend_from_slice(&samples[at + CHANNELS..]);
            report.dropped_frames = 1;
            self.drift += FRAME_TICKS;
        }
        self.since_slip = frames - due_in;
        out
    }
}

#[cfg(test)]
#[path = "clock_tests.rs"]
mod tests;

pub fn frames_to_ticks(frames: u64) -> i64 {
    (i128::from(frames) * i128::from(TICKS_PER_SECOND) / i128::from(SAMPLE_RATE)) as i64
}

pub fn ticks_to_frames(ticks: i64) -> usize {
    let frames = (i128::from(ticks.max(0)) * i128::from(SAMPLE_RATE)
        + i128::from(TICKS_PER_SECOND / 2))
        / i128::from(TICKS_PER_SECOND);
    usize::try_from(frames).unwrap_or(usize::MAX)
}
