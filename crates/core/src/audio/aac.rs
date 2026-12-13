use std::mem::ManuallyDrop;

use windows::Win32::Media::MediaFoundation::{
    IMFTransform, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
};

use super::adts::asc_from_user_data;
use super::clock::frames_to_ticks;
use super::com::ComApartment;
use super::error::{AudioError, AudioResult, WinContext};
use super::mf::MfRuntime;
use super::mft;
use super::{AAC_FRAME_SAMPLES, AacFrame, CHANNELS, PcmBlock};

pub const SUPPORTED_BITRATES_KBPS: [u32; 4] = [96, 128, 160, 192];
pub const DEFAULT_BITRATE_KBPS: u32 = 160;
const MIN_OUTPUT_BUFFER: u32 = 8_192;
const DISCONTINUITY_TOLERANCE: i64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Priming {
    pub first_input_pts: i64,
    pub first_output_mf_time: Option<i64>,
    pub input_frames_before_first_output: u64,
}

impl Priming {
    pub fn mf_time_offset(&self) -> Option<i64> {
        self.first_output_mf_time.map(|t| t - self.first_input_pts)
    }
}

enum Pull {
    Frame(AacFrame),
    Empty,
    NeedInput,
}

pub struct AacEncoder {
    transform: IMFTransform,
    asc: Vec<u8>,
    bitrate_kbps: u32,
    output_capacity: u32,
    provides_samples: bool,
    first_input_pts: Option<i64>,
    input_frames: u64,
    output_frames: u64,
    priming: Option<Priming>,
    segments: u64,
    _mf: MfRuntime,
    _com: ComApartment,
}

impl AacEncoder {
    pub fn new(bitrate_kbps: u32) -> AudioResult<Self> {
        if !SUPPORTED_BITRATES_KBPS.contains(&bitrate_kbps) {
            return Err(AudioError::InvalidBitrate(bitrate_kbps));
        }
        let com = ComApartment::enter()?;
        let mf = MfRuntime::acquire()?;
        let transform = mft::create_aac_transform()?;
        unsafe {
            transform
                .SetOutputType(0, &mft::aac_output_type(bitrate_kbps)?, 0)
                .ctx("IMFTransform::SetOutputType")?;
            transform
                .SetInputType(0, &mft::pcm_input_type()?, 0)
                .ctx("IMFTransform::SetInputType")?;
        }
        let output_type =
            unsafe { transform.GetOutputCurrentType(0) }.ctx("GetOutputCurrentType")?;
        let asc = asc_from_user_data(&mft::user_data(&output_type)?)?;
        let info = unsafe { transform.GetOutputStreamInfo(0) }.ctx("GetOutputStreamInfo")?;
        let provided =
            MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
        unsafe {
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .ctx("MFT begin streaming")?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .ctx("MFT start of stream")?;
        }
        Ok(Self {
            transform,
            asc,
            bitrate_kbps,
            output_capacity: info.cbSize.max(MIN_OUTPUT_BUFFER),
            provides_samples: info.dwFlags & provided as u32 != 0,
            first_input_pts: None,
            input_frames: 0,
            output_frames: 0,
            priming: None,
            segments: 1,
            _mf: mf,
            _com: com,
        })
    }

    pub fn audio_specific_config(&self) -> &[u8] {
        &self.asc
    }

    pub fn bitrate_kbps(&self) -> u32 {
        self.bitrate_kbps
    }

    pub fn priming(&self) -> Option<Priming> {
        self.priming
    }

    pub fn input_frames(&self) -> u64 {
        self.input_frames
    }

    pub fn output_frames(&self) -> u64 {
        self.output_frames
    }

    pub fn encode(&mut self, block: &PcmBlock) -> AudioResult<Vec<AacFrame>> {
        if !block.samples.len().is_multiple_of(CHANNELS) {
            return Err(AudioError::OddSampleCount(block.samples.len()));
        }
        let mut frames = Vec::new();
        if block.samples.is_empty() {
            return Ok(frames);
        }
        if self.is_discontinuous(block.pts) {
            frames = self.restart_segment()?;
        }
        self.first_input_pts.get_or_insert(block.pts);
        let sample = mft::input_sample(&block.samples, block.pts, block.duration())?;
        let accepted = unsafe { self.transform.ProcessInput(0, &sample, 0) };
        match accepted {
            Err(error) if error.code() == MF_E_NOTACCEPTING => {
                self.drain_output(&mut frames)?;
                unsafe { self.transform.ProcessInput(0, &sample, 0) }
                    .ctx("IMFTransform::ProcessInput retry")?;
            }
            other => other.ctx("IMFTransform::ProcessInput")?,
        }
        self.input_frames += block.frames() as u64;
        self.drain_output(&mut frames)?;
        Ok(frames)
    }

    pub fn flush(&mut self) -> AudioResult<Vec<AacFrame>> {
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)
                .ctx("MFT end of stream")?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)
                .ctx("MFT drain")?;
        }
        let mut frames = Vec::new();
        self.drain_output(&mut frames)?;
        Ok(frames)
    }

    pub fn segments(&self) -> u64 {
        self.segments
    }

    fn is_discontinuous(&self, pts: i64) -> bool {
        self.first_input_pts
            .map(|origin| origin + frames_to_ticks(self.input_frames))
            .is_some_and(|expected| (pts - expected).abs() > DISCONTINUITY_TOLERANCE)
    }

    fn restart_segment(&mut self) -> AudioResult<Vec<AacFrame>> {
        let frames = self.flush()?;
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
        }
        .ctx("MFT restart stream")?;
        self.first_input_pts = None;
        self.input_frames = 0;
        self.output_frames = 0;
        self.segments += 1;
        Ok(frames)
    }

    fn drain_output(&mut self, out: &mut Vec<AacFrame>) -> AudioResult<()> {
        loop {
            match self.pull_output()? {
                Pull::Frame(frame) => out.push(frame),
                Pull::Empty => {}
                Pull::NeedInput => return Ok(()),
            }
        }
    }

    fn pull_output(&mut self) -> AudioResult<Pull> {
        let provided = if self.provides_samples {
            None
        } else {
            Some(mft::output_sample(self.output_capacity)?)
        };
        let mut buffer = MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(provided),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        };
        let mut status = 0u32;
        let result = unsafe {
            self.transform
                .ProcessOutput(0, std::slice::from_mut(&mut buffer), &mut status)
        };
        let sample = unsafe { ManuallyDrop::take(&mut buffer.pSample) };
        drop(unsafe { ManuallyDrop::take(&mut buffer.pEvents) });
        match result {
            Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                return Ok(Pull::NeedInput);
            }
            other => other.ctx("IMFTransform::ProcessOutput")?,
        }
        let Some(sample) = sample else {
            return Ok(Pull::Empty);
        };
        let data = mft::sample_bytes(&sample)?;
        if data.is_empty() {
            return Ok(Pull::Empty);
        }
        let mf_time = unsafe { sample.GetSampleTime() }.ok();
        Ok(Pull::Frame(self.make_frame(data, mf_time)))
    }

    fn make_frame(&mut self, data: Vec<u8>, mf_time: Option<i64>) -> AacFrame {
        let origin = self.first_input_pts.unwrap_or(0);
        if self.priming.is_none() {
            self.priming = Some(Priming {
                first_input_pts: origin,
                first_output_mf_time: mf_time,
                input_frames_before_first_output: self.input_frames,
            });
        }
        let index = self.output_frames;
        self.output_frames += 1;
        let start = frames_to_ticks(index * AAC_FRAME_SAMPLES);
        let end = frames_to_ticks((index + 1) * AAC_FRAME_SAMPLES);
        AacFrame {
            pts: origin + start,
            duration: end - start,
            data,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::TICKS_PER_SECOND;

    fn tone_blocks(start_pts: i64, blocks: usize) -> Vec<PcmBlock> {
        (0..blocks)
            .map(|b| {
                let samples = (0..480)
                    .flat_map(|i| {
                        let n = (b * 480 + i) as f64;
                        let v = ((n * 2.0 * std::f64::consts::PI * 440.0 / 48_000.0).sin()
                            * 8_000.0) as i16;
                        [v, v]
                    })
                    .collect();
                PcmBlock {
                    pts: start_pts + frames_to_ticks((b * 480) as u64),
                    samples,
                }
            })
            .collect()
    }

    fn encode_all(encoder: &mut AacEncoder, blocks: &[PcmBlock]) -> Vec<AacFrame> {
        let mut frames = Vec::new();
        for block in blocks {
            frames.extend(encoder.encode(block).unwrap());
        }
        frames
    }

    #[test]
    fn rejects_unsupported_bitrate() {
        assert!(matches!(
            AacEncoder::new(64),
            Err(AudioError::InvalidBitrate(64))
        ));
    }

    #[test]
    fn encodes_lc_frames_with_contiguous_pts() {
        let mut encoder = AacEncoder::new(DEFAULT_BITRATE_KBPS).unwrap();
        assert_eq!(encoder.audio_specific_config(), &[0x11, 0x90]);
        let start = 5 * TICKS_PER_SECOND;
        let mut frames = encode_all(&mut encoder, &tone_blocks(start, 100));
        frames.extend(encoder.flush().unwrap());
        assert_eq!(frames.len(), 47);
        assert_eq!(frames[0].pts, start);
        for (k, pair) in frames.windows(2).enumerate() {
            assert_eq!(pair[0].pts + pair[0].duration, pair[1].pts, "frame {k}");
            assert!(!pair[0].data.is_empty());
        }
        let priming = encoder.priming().unwrap();
        assert_eq!(priming.first_input_pts, start);
    }

    #[test]
    fn timeline_jump_starts_new_segment() {
        let mut encoder = AacEncoder::new(128).unwrap();
        let first = encode_all(&mut encoder, &tone_blocks(0, 20));
        let resume = 60 * TICKS_PER_SECOND;
        let second = encode_all(&mut encoder, &tone_blocks(resume, 20));
        assert_eq!(encoder.segments(), 2);
        let resumed = second.iter().position(|f| f.pts >= resume).unwrap();
        assert_eq!(second[resumed].pts, resume);
        assert!(
            first
                .iter()
                .chain(&second[..resumed])
                .all(|f| f.pts < frames_to_ticks(20 * 480 + 1_024))
        );
    }
}
