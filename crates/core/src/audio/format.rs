use super::error::{AudioError, AudioResult};

pub const TAG_PCM: u16 = 1;
pub const TAG_IEEE_FLOAT: u16 = 3;
pub const TAG_EXTENSIBLE: u16 = 0xFFFE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleKind {
    F32,
    I16,
    I24,
    I32,
}

impl SampleKind {
    fn bytes(self) -> usize {
        match self {
            Self::I16 => 2,
            Self::I24 => 3,
            Self::F32 | Self::I32 => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaveHeader {
    pub tag: u16,
    pub channels: u16,
    pub rate: u32,
    pub block_align: u16,
    pub bits: u16,
    pub sub_tag: Option<u32>,
    pub channel_mask: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamFormat {
    pub kind: SampleKind,
    pub channels: usize,
    pub rate: u32,
    pub block_align: usize,
    pub channel_mask: u32,
}

impl StreamFormat {
    pub fn from_header(header: &WaveHeader) -> AudioResult<Self> {
        let tag = effective_tag(header)?;
        let kind = sample_kind(tag, header.bits)?;
        let channels = usize::from(header.channels);
        let block_align = usize::from(header.block_align);
        if channels == 0 || header.rate == 0 || block_align < channels * kind.bytes() {
            return Err(AudioError::UnsupportedFormat(format!("{header:?}")));
        }
        Ok(Self {
            kind,
            channels,
            rate: header.rate,
            block_align,
            channel_mask: header.channel_mask.unwrap_or(0),
        })
    }
}

fn effective_tag(header: &WaveHeader) -> AudioResult<u16> {
    if header.tag != TAG_EXTENSIBLE {
        return Ok(header.tag);
    }
    header
        .sub_tag
        .and_then(|sub| u16::try_from(sub).ok())
        .ok_or_else(|| {
            AudioError::UnsupportedFormat(format!("extensible without subformat: {header:?}"))
        })
}

fn sample_kind(tag: u16, bits: u16) -> AudioResult<SampleKind> {
    match (tag, bits) {
        (TAG_IEEE_FLOAT, 32) => Ok(SampleKind::F32),
        (TAG_PCM, 16) => Ok(SampleKind::I16),
        (TAG_PCM, 24) => Ok(SampleKind::I24),
        (TAG_PCM, 32) => Ok(SampleKind::I32),
        _ => Err(AudioError::UnsupportedFormat(format!(
            "tag {tag} with {bits} bits"
        ))),
    }
}

pub fn decode_to_f32(
    data: &[u8],
    frames: usize,
    format: &StreamFormat,
    silent: bool,
    out: &mut Vec<f32>,
) {
    out.clear();
    if silent {
        out.resize(frames * format.channels, 0.0);
        return;
    }
    let width = format.kind.bytes();
    out.reserve(frames * format.channels);
    for frame in data.chunks_exact(format.block_align).take(frames) {
        for channel in 0..format.channels {
            let start = channel * width;
            out.push(decode_sample(&frame[start..start + width], format.kind));
        }
    }
}

fn decode_sample(bytes: &[u8], kind: SampleKind) -> f32 {
    match kind {
        SampleKind::F32 => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        SampleKind::I16 => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32_768.0,
        SampleKind::I24 => {
            let value = i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8;
            value as f32 / 8_388_608.0
        }
        SampleKind::I32 => {
            let value = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            (f64::from(value) / 2_147_483_648.0) as f32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(tag: u16, bits: u16, channels: u16, sub_tag: Option<u32>) -> WaveHeader {
        WaveHeader {
            tag,
            channels,
            rate: 48_000,
            block_align: channels * bits / 8,
            bits,
            sub_tag,
            channel_mask: None,
        }
    }

    #[test]
    fn parses_extensible_float() {
        let format = StreamFormat::from_header(&header(TAG_EXTENSIBLE, 32, 2, Some(3))).unwrap();
        assert_eq!(format.kind, SampleKind::F32);
        assert_eq!(format.channels, 2);
        assert_eq!(format.block_align, 8);
    }

    #[test]
    fn rejects_unknown_formats() {
        assert!(StreamFormat::from_header(&header(TAG_PCM, 8, 2, None)).is_err());
        assert!(StreamFormat::from_header(&header(TAG_EXTENSIBLE, 32, 2, None)).is_err());
        assert!(StreamFormat::from_header(&header(TAG_IEEE_FLOAT, 32, 0, None)).is_err());
    }

    #[test]
    fn decodes_integer_samples() {
        let format = StreamFormat::from_header(&header(TAG_PCM, 24, 1, None)).unwrap();
        let mut out = Vec::new();
        decode_to_f32(
            &[0x00, 0x00, 0x40, 0x00, 0x00, 0xC0],
            2,
            &format,
            false,
            &mut out,
        );
        assert_eq!(out, vec![0.5, -0.5]);
        let format = StreamFormat::from_header(&header(TAG_PCM, 16, 2, None)).unwrap();
        decode_to_f32(&[0x00, 0x80, 0xFF, 0x7F], 1, &format, false, &mut out);
        assert_eq!(out[0], -1.0);
        assert!((out[1] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn silent_packets_decode_to_zeros() {
        let format = StreamFormat::from_header(&header(TAG_IEEE_FLOAT, 32, 2, None)).unwrap();
        let data: Vec<u8> = 0.75f32.to_le_bytes().repeat(8);
        let mut out = Vec::new();
        decode_to_f32(&data, 4, &format, true, &mut out);
        assert_eq!(out, vec![0.0; 8]);
        decode_to_f32(&[], 3, &format, true, &mut out);
        assert_eq!(out, vec![0.0; 6]);
        decode_to_f32(&data, 4, &format, false, &mut out);
        assert_eq!(out, vec![0.75; 8]);
        decode_to_f32(&data, 9, &format, false, &mut out);
        assert_eq!(out.len(), 8);
    }
}
