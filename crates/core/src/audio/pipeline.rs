use super::format::{StreamFormat, decode_to_f32};
use super::mix::{ChannelMixer, f32_to_i16_into};
use super::resample::Resampler;
use super::{SAMPLE_RATE, TICKS_PER_SECOND};

pub struct PacketConverter {
    format: StreamFormat,
    mixer: ChannelMixer,
    resampler: Option<Resampler>,
    decoded: Vec<f32>,
    mixed: Vec<f32>,
    resampled: Vec<f32>,
}

pub struct Converted<'a> {
    pub samples: &'a [i16],
    pub offset_ticks: i64,
}

impl PacketConverter {
    pub fn new(format: StreamFormat) -> Self {
        let resampler =
            (format.rate != SAMPLE_RATE).then(|| Resampler::new(format.rate, SAMPLE_RATE));
        Self {
            mixer: ChannelMixer::new(format.channels, format.channel_mask),
            format,
            resampler,
            decoded: Vec::new(),
            mixed: Vec::new(),
            resampled: Vec::new(),
        }
    }

    pub fn format(&self) -> &StreamFormat {
        &self.format
    }

    pub fn convert<'a>(
        &mut self,
        data: &[u8],
        frames: usize,
        silent: bool,
        out: &'a mut Vec<i16>,
    ) -> Converted<'a> {
        decode_to_f32(data, frames, &self.format, silent, &mut self.decoded);
        self.mixer.mix(&self.decoded, &mut self.mixed);
        let offset_ticks = match self.resampler.as_mut() {
            Some(resampler) => {
                let offset_frames = resampler.process(&self.mixed, &mut self.resampled);
                f32_to_i16_into(&self.resampled, out);
                (offset_frames * TICKS_PER_SECOND as f64 / f64::from(self.format.rate)).round()
                    as i64
            }
            None => {
                f32_to_i16_into(&self.mixed, out);
                0
            }
        };
        Converted {
            samples: out,
            offset_ticks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::format::{TAG_IEEE_FLOAT, WaveHeader};

    fn float_format(channels: u16, rate: u32) -> StreamFormat {
        StreamFormat::from_header(&WaveHeader {
            tag: TAG_IEEE_FLOAT,
            channels,
            rate,
            block_align: channels * 4,
            bits: 32,
            sub_tag: None,
            channel_mask: None,
        })
        .unwrap()
    }

    fn bytes(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn native_rate_converts_without_offset() {
        let mut converter = PacketConverter::new(float_format(1, 48_000));
        let mut out = Vec::new();
        let converted = converter.convert(&bytes(&[0.5, -0.5]), 2, false, &mut out);
        assert_eq!(converted.offset_ticks, 0);
        assert_eq!(converted.samples, &[16_384, 16_384, -16_384, -16_384]);
    }

    #[test]
    fn resampled_packets_report_negative_offset() {
        let mut converter = PacketConverter::new(float_format(2, 44_100));
        let packet = bytes(&vec![0.25; 441 * 2]);
        let mut out = Vec::new();
        let first = converter
            .convert(&packet, 441, false, &mut out)
            .offset_ticks;
        assert_eq!(first, 0);
        let second = converter.convert(&packet, 441, false, &mut out);
        assert!(second.offset_ticks < 0 && second.offset_ticks > -5_000);
        assert!((475..=482).contains(&(second.samples.len() / 2)));
    }

    #[test]
    fn silent_packets_produce_zeros() {
        let mut converter = PacketConverter::new(float_format(6, 48_000));
        let mut out = Vec::new();
        let converted = converter.convert(&bytes(&[0.9; 12]), 2, true, &mut out);
        assert_eq!(converted.samples, &[0, 0, 0, 0]);
    }
}
