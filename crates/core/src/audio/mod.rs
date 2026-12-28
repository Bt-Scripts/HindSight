mod aac;
mod aac_decode;
mod adts;
mod capture;
mod clock;
mod com;
mod error;
mod format;
mod mf;
mod mft;
mod mix;
mod notify;
mod pipeline;
mod resample;
mod stats;
mod wasapi;

pub use aac::{AacEncoder, DEFAULT_BITRATE_KBPS, Priming, SUPPORTED_BITRATES_KBPS};
pub use aac_decode::AacDecoder;
pub use adts::{AscInfo, asc_from_user_data};
pub use capture::{AudioCapture, CaptureConfig};
pub use clock::{
    ClockConfig, ClockPacket, ClockReport, SampleClock, frames_to_ticks, ticks_to_frames,
};
pub use error::{AudioError, AudioResult};
pub use format::{SampleKind, StreamFormat, WaveHeader, decode_to_f32};
pub use mf::MfRuntime;
pub use mix::{ChannelMixer, f32_to_i16, f32_to_i16_into};
pub use pipeline::PacketConverter;
pub use resample::Resampler;
pub use stats::CaptureStatsSnapshot;
pub use wasapi::AudioSource;

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
pub const TICKS_PER_SECOND: i64 = 10_000_000;
pub const AAC_FRAME_SAMPLES: u64 = 1_024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcmBlock {
    pub pts: i64,
    pub samples: Vec<i16>,
}

impl PcmBlock {
    pub fn frames(&self) -> usize {
        self.samples.len() / CHANNELS
    }

    pub fn duration(&self) -> i64 {
        frames_to_ticks(self.frames() as u64)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AacFrame {
    pub pts: i64,
    pub duration: i64,
    pub data: Vec<u8>,
}
