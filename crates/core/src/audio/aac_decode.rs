use std::mem::ManuallyDrop;

use windows::Win32::Media::MediaFoundation::{
    IMFTransform, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
    MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
};

use super::com::ComApartment;
use super::error::{AudioResult, WinContext};
use super::mf::MfRuntime;
use super::mft;

const MIN_OUTPUT_BUFFER: u32 = 16_384;
const SAMPLE_BYTES: usize = 2;

pub struct AacDecoder {
    transform: IMFTransform,
    output_capacity: u32,
    provides_samples: bool,
    _mf: MfRuntime,
    _com: ComApartment,
}

impl AacDecoder {
    pub fn new(audio_specific_config: &[u8]) -> AudioResult<Self> {
        let com = ComApartment::enter()?;
        let mf = MfRuntime::acquire()?;
        let transform = mft::create_aac_decoder()?;
        unsafe {
            transform
                .SetInputType(0, &mft::aac_input_type(audio_specific_config)?, 0)
                .ctx("AAC decoder SetInputType")?;
            transform.SetOutputType(0, &mft::pcm_type()?, 0).ctx("AAC decoder SetOutputType")?;
        }
        let info = unsafe { transform.GetOutputStreamInfo(0) }.ctx("AAC decoder GetOutputStreamInfo")?;
        let provided = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
        unsafe {
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .ctx("AAC decoder begin streaming")?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .ctx("AAC decoder start of stream")?;
        }
        Ok(Self {
            transform,
            output_capacity: info.cbSize.max(MIN_OUTPUT_BUFFER),
            provides_samples: info.dwFlags & provided as u32 != 0,
            _mf: mf,
            _com: com,
        })
    }

    pub fn decode(&mut self, frame: &[u8], pts: i64, duration: i64) -> AudioResult<Vec<i16>> {
        let sample = mft::byte_sample(frame, pts, duration)?;
        let mut out = Vec::new();
        match unsafe { self.transform.ProcessInput(0, &sample, 0) } {
            Err(error) if error.code() == MF_E_NOTACCEPTING => {
                self.drain_output(&mut out)?;
                unsafe { self.transform.ProcessInput(0, &sample, 0) }.ctx("AAC decoder ProcessInput retry")?;
            }
            other => other.ctx("AAC decoder ProcessInput")?,
        }
        self.drain_output(&mut out)?;
        Ok(out)
    }

    pub fn flush(&mut self) -> AudioResult<Vec<i16>> {
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)
                .ctx("AAC decoder end of stream")?;
            self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0).ctx("AAC decoder drain")?;
        }
        let mut out = Vec::new();
        self.drain_output(&mut out)?;
        Ok(out)
    }

    fn drain_output(&mut self, out: &mut Vec<i16>) -> AudioResult<()> {
        while self.pull_output(out)? {}
        Ok(())
    }

    fn pull_output(&mut self, out: &mut Vec<i16>) -> AudioResult<bool> {
        let provided = if self.provides_samples { None } else { Some(mft::output_sample(self.output_capacity)?) };
        let mut buffer = MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(provided),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        };
        let mut status = 0u32;
        let result = unsafe { self.transform.ProcessOutput(0, std::slice::from_mut(&mut buffer), &mut status) };
        let sample = unsafe { ManuallyDrop::take(&mut buffer.pSample) };
        drop(unsafe { ManuallyDrop::take(&mut buffer.pEvents) });
        match result {
            Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
            Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                unsafe { self.transform.SetOutputType(0, &mft::pcm_type()?, 0) }
                    .ctx("AAC decoder output format change")?;
                return Ok(true);
            }
            other => other.ctx("AAC decoder ProcessOutput")?,
        }
        if let Some(sample) = sample {
            let bytes = mft::sample_bytes(&sample)?;
            out.extend(bytes.as_chunks::<SAMPLE_BYTES>().0.iter().map(|b| i16::from_le_bytes(*b)));
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AAC_FRAME_SAMPLES, AacEncoder, CHANNELS, PcmBlock};

    #[test]
    fn gives_one_block_of_samples_per_aac_frame() {
        let mut encoder = AacEncoder::new(160).unwrap();
        let samples: Vec<i16> = (0..48_000).flat_map(|n| [((n % 100) * 80) as i16; 2]).collect();
        let mut frames = encoder.encode(&PcmBlock { pts: 0, samples }).unwrap();
        frames.extend(encoder.flush().unwrap());
        let mut decoder = AacDecoder::new(encoder.audio_specific_config()).unwrap();
        let mut decoded = 0;
        for frame in &frames {
            decoded += decoder.decode(&frame.data, frame.pts, frame.duration).unwrap().len();
        }
        decoded += decoder.flush().unwrap().len();
        assert_eq!(decoded, frames.len() * AAC_FRAME_SAMPLES as usize * CHANNELS);
    }

    #[test]
    fn a_bad_configuration_is_an_error() {
        assert!(AacDecoder::new(&[]).is_err());
    }
}
