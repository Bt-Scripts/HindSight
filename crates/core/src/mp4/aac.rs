use super::bits::BitReader;
use super::error::Mp4Error;

const OBJECT_TYPE_AAC_LC: u32 = 2;
const ESCAPE_FREQUENCY_INDEX: u32 = 15;
const SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AacConfig {
    pub object_type: u8,
    pub sample_rate: u32,
    pub channel_config: u8,
}

pub fn audio_specific_config(sample_rate: u32, channels: u16) -> Result<Vec<u8>, Mp4Error> {
    let index = SAMPLE_RATES
        .iter()
        .position(|&rate| rate == sample_rate)
        .ok_or(Mp4Error::InvalidAudioConfig("unsupported sample rate"))?;
    let channel_config = channel_config_for(channels)?;
    let packed =
        (OBJECT_TYPE_AAC_LC << 11) | ((index as u32) << 7) | (u32::from(channel_config) << 3);
    Ok((packed as u16).to_be_bytes().to_vec())
}

fn channel_config_for(channels: u16) -> Result<u8, Mp4Error> {
    match channels {
        1..=6 => Ok(channels as u8),
        8 => Ok(7),
        _ => Err(Mp4Error::InvalidAudioConfig("unsupported channel count")),
    }
}

pub fn parse_audio_specific_config(data: &[u8]) -> Result<AacConfig, Mp4Error> {
    let truncated = || Mp4Error::InvalidAudioConfig("truncated");
    let mut reader = BitReader::new(data);
    let object_type = reader.bits(5).ok_or_else(truncated)?;
    if object_type == 31 {
        return Err(Mp4Error::InvalidAudioConfig("extended object type"));
    }
    let index = reader.bits(4).ok_or_else(truncated)?;
    let sample_rate = if index == ESCAPE_FREQUENCY_INDEX {
        reader.bits(24).ok_or_else(truncated)?
    } else {
        *SAMPLE_RATES
            .get(index as usize)
            .ok_or(Mp4Error::InvalidAudioConfig("reserved frequency index"))?
    };
    let channel_config = reader.bits(4).ok_or_else(truncated)?;
    Ok(AacConfig {
        object_type: object_type as u8,
        sample_rate,
        channel_config: channel_config as u8,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_48k_matches_the_well_known_bytes() {
        assert_eq!(audio_specific_config(48_000, 2).unwrap(), vec![0x11, 0x90]);
    }

    #[test]
    fn other_common_configurations() {
        assert_eq!(audio_specific_config(44_100, 2).unwrap(), vec![0x12, 0x10]);
        assert_eq!(audio_specific_config(48_000, 1).unwrap(), vec![0x11, 0x88]);
        assert_eq!(audio_specific_config(96_000, 6).unwrap(), vec![0x10, 0x30]);
    }

    #[test]
    fn parse_inverts_build() {
        for (rate, channels, config) in
            [(48_000, 2, 2), (44_100, 1, 1), (8_000, 8, 7), (7_350, 3, 3)]
        {
            let bytes = audio_specific_config(rate, channels).unwrap();
            let parsed = parse_audio_specific_config(&bytes).unwrap();
            assert_eq!(
                parsed,
                AacConfig {
                    object_type: 2,
                    sample_rate: rate,
                    channel_config: config
                }
            );
        }
    }

    #[test]
    fn explicit_sample_rate_is_parsed() {
        let packed: u64 = (2 << 35) | (15 << 31) | (12_345 << 7) | (2 << 3);
        let bytes = &packed.to_be_bytes()[3..];
        let parsed = parse_audio_specific_config(bytes).unwrap();
        assert_eq!(parsed.sample_rate, 12_345);
        assert_eq!(parsed.channel_config, 2);
    }

    #[test]
    fn unsupported_inputs_are_rejected() {
        assert!(audio_specific_config(12_345, 2).is_err());
        assert!(audio_specific_config(48_000, 0).is_err());
        assert!(audio_specific_config(48_000, 7).is_err());
        assert!(parse_audio_specific_config(&[]).is_err());
        assert!(parse_audio_specific_config(&[0x11]).is_err());
        assert!(parse_audio_specific_config(&[0xF8, 0x00]).is_err());
        assert!(parse_audio_specific_config(&[0x17, 0x90]).is_err());
    }
}
