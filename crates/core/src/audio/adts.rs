use super::error::{AudioError, AudioResult};

pub const HEAAC_INFO_TAIL_BYTES: usize = 12;
const ADTS_HEADER_BYTES: usize = 7;
const MAX_ADTS_FRAME: usize = (1 << 13) - 1;

pub fn asc_from_user_data(user_data: &[u8]) -> AudioResult<Vec<u8>> {
    if user_data.len() < HEAAC_INFO_TAIL_BYTES + 2 {
        return Err(AudioError::InvalidUserData(
            "shorter than HEAACWAVEINFO tail plus 2 bytes",
        ));
    }
    let payload_type = u16::from_le_bytes([user_data[0], user_data[1]]);
    if payload_type != 0 {
        return Err(AudioError::InvalidUserData("payload type is not raw AAC"));
    }
    let asc = user_data[HEAAC_INFO_TAIL_BYTES..].to_vec();
    AscInfo::parse(&asc)?;
    Ok(asc)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AscInfo {
    pub object_type: u8,
    pub sampling_index: u8,
    pub channel_config: u8,
}

impl AscInfo {
    pub fn parse(asc: &[u8]) -> AudioResult<Self> {
        let [b0, b1, ..] = *asc else {
            return Err(AudioError::UnsupportedAsc("shorter than 2 bytes"));
        };
        let object_type = b0 >> 3;
        let sampling_index = ((b0 & 0x07) << 1) | (b1 >> 7);
        let channel_config = (b1 >> 3) & 0x0F;
        if object_type == 0 || object_type > 4 {
            return Err(AudioError::UnsupportedAsc("ADTS needs object type 1 to 4"));
        }
        if sampling_index > 12 {
            return Err(AudioError::UnsupportedAsc("explicit sampling frequency"));
        }
        if channel_config == 0 || channel_config > 7 {
            return Err(AudioError::UnsupportedAsc(
                "channel configuration outside 1 to 7",
            ));
        }
        Ok(Self {
            object_type,
            sampling_index,
            channel_config,
        })
    }

    pub fn adts_header(&self, payload_len: usize) -> AudioResult<[u8; ADTS_HEADER_BYTES]> {
        let len = payload_len + ADTS_HEADER_BYTES;
        if len > MAX_ADTS_FRAME {
            return Err(AudioError::AdtsFrameTooLarge(len));
        }
        let profile = self.object_type - 1;
        Ok([
            0xFF,
            0xF1,
            (profile << 6) | (self.sampling_index << 2) | (self.channel_config >> 2),
            ((self.channel_config & 0x03) << 6) | ((len >> 11) & 0x03) as u8,
            ((len >> 3) & 0xFF) as u8,
            (((len & 0x07) << 5) as u8) | 0x1F,
            0xFC,
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LC_48K_STEREO: [u8; 2] = [0x11, 0x90];

    fn user_data(asc: &[u8]) -> Vec<u8> {
        let mut blob = vec![0u8; HEAAC_INFO_TAIL_BYTES];
        blob[2] = 0xFE;
        blob[4] = 0x01;
        blob.extend_from_slice(asc);
        blob
    }

    #[test]
    fn extracts_asc_after_heaacwaveinfo_tail() {
        assert_eq!(
            asc_from_user_data(&user_data(&LC_48K_STEREO)).unwrap(),
            LC_48K_STEREO.to_vec()
        );
    }

    #[test]
    fn rejects_bad_user_data() {
        assert!(asc_from_user_data(&[0u8; 13]).is_err());
        let mut adts = user_data(&LC_48K_STEREO);
        adts[0] = 1;
        assert!(asc_from_user_data(&adts).is_err());
        assert!(asc_from_user_data(&user_data(&[0xF8, 0x00])).is_err());
    }

    #[test]
    fn parses_lc_48k_stereo() {
        let info = AscInfo::parse(&LC_48K_STEREO).unwrap();
        assert_eq!(
            info,
            AscInfo {
                object_type: 2,
                sampling_index: 3,
                channel_config: 2
            }
        );
    }

    #[test]
    fn builds_adts_header() {
        let info = AscInfo::parse(&LC_48K_STEREO).unwrap();
        assert_eq!(
            info.adts_header(100).unwrap(),
            [0xFF, 0xF1, 0x4C, 0x80, 0x0D, 0x7F, 0xFC]
        );
        assert_eq!(
            info.adts_header(8_000).unwrap(),
            [0xFF, 0xF1, 0x4C, 0x83, 0xE8, 0xFF, 0xFC]
        );
        assert!(info.adts_header(MAX_ADTS_FRAME).is_err());
    }

    #[test]
    fn adts_header_encodes_mono_44k() {
        let info = AscInfo::parse(&[0x12, 0x08]).unwrap();
        assert_eq!(
            info,
            AscInfo {
                object_type: 2,
                sampling_index: 4,
                channel_config: 1
            }
        );
        assert_eq!(
            info.adts_header(0).unwrap(),
            [0xFF, 0xF1, 0x50, 0x40, 0x00, 0xFF, 0xFC]
        );
    }
}
