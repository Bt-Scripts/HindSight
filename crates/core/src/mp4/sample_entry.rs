use super::boxes::{Be, full_box, mp4_box};
use super::error::Mp4Error;
use super::h264::avcc_record;
use crate::buffer::index::{AudioFormat, VideoFormat};

const TAG_ES_DESCRIPTOR: u8 = 0x03;
const TAG_DECODER_CONFIG: u8 = 0x04;
const TAG_DECODER_SPECIFIC_INFO: u8 = 0x05;
const TAG_SL_CONFIG: u8 = 0x06;
const OBJECT_TYPE_AAC: u8 = 0x40;
const STREAM_TYPE_AUDIO: u8 = 0x15;
const MAX_AUDIO_BUFFER: u32 = 0x00FF_FFFF;
const COMPRESSOR_NAME: &[u8] = b"Hindsight";
const FIXED_SAMPLE_RATE_LIMIT: u32 = 0xFFFF;

fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    out.extend(descriptor_length(body.len()));
    out.extend_from_slice(body);
    out
}

fn descriptor_length(mut length: usize) -> Vec<u8> {
    let mut groups = vec![(length & 0x7F) as u8];
    length >>= 7;
    while length > 0 {
        groups.push((length & 0x7F) as u8 | 0x80);
        length >>= 7;
    }
    groups.reverse();
    groups
}

pub fn esds_box(track_id: u32, config: &[u8], bitrate: u32) -> Vec<u8> {
    let mut specific = Be::new();
    specific.bytes(&descriptor(TAG_DECODER_SPECIFIC_INFO, config));
    let mut decoder = Be::new();
    decoder.u8(OBJECT_TYPE_AAC).u8(STREAM_TYPE_AUDIO);
    decoder.bytes(&MAX_AUDIO_BUFFER.to_be_bytes()[1..]);
    decoder.u32(bitrate).u32(bitrate);
    decoder.bytes(&specific.into_vec());
    let mut es = Be::new();
    es.u16(track_id as u16).u8(0);
    es.bytes(&descriptor(TAG_DECODER_CONFIG, &decoder.into_vec()));
    es.bytes(&descriptor(TAG_SL_CONFIG, &[0x02]));
    full_box(
        b"esds",
        0,
        0,
        &descriptor(TAG_ES_DESCRIPTOR, &es.into_vec()),
    )
}

pub fn mp4a_entry(track_id: u32, format: &AudioFormat) -> Result<Vec<u8>, Mp4Error> {
    if format.audio_specific_config.is_empty() {
        return Err(Mp4Error::InvalidAudioConfig("empty AudioSpecificConfig"));
    }
    let mut entry = Be::new();
    entry.zeros(6).u16(1);
    entry.zeros(8);
    entry.u16(format.channels).u16(16).u16(0).u16(0);
    entry.u32(format.sample_rate.min(FIXED_SAMPLE_RATE_LIMIT) << 16);
    entry.bytes(&esds_box(track_id, &format.audio_specific_config, 0));
    Ok(mp4_box(b"mp4a", &entry.into_vec()))
}

pub fn avc1_entry(format: &VideoFormat) -> Result<Vec<u8>, Mp4Error> {
    let width = u16::try_from(format.width).map_err(|_| Mp4Error::OutOfRange("video width"))?;
    let height = u16::try_from(format.height).map_err(|_| Mp4Error::OutOfRange("video height"))?;
    let record = avcc_record(&format.sps, &format.pps)?;
    let mut entry = Be::new();
    entry.zeros(6).u16(1);
    entry.u16(0).u16(0).zeros(12);
    entry.u16(width).u16(height);
    entry.u32(0x0048_0000).u32(0x0048_0000).u32(0).u16(1);
    let mut name = [0u8; 32];
    name[0] = COMPRESSOR_NAME.len() as u8;
    name[1..=COMPRESSOR_NAME.len()].copy_from_slice(COMPRESSOR_NAME);
    entry.bytes(&name);
    entry.u16(0x0018).i16(-1);
    entry.bytes(&mp4_box(b"avcC", &record));
    Ok(mp4_box(b"avc1", &entry.into_vec()))
}

pub fn stsd_box(entry: &[u8]) -> Vec<u8> {
    let mut body = Be::new();
    body.u32(1).bytes(entry);
    full_box(b"stsd", 0, 0, &body.into_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_lengths_use_the_expandable_encoding() {
        assert_eq!(descriptor_length(0), vec![0]);
        assert_eq!(descriptor_length(127), vec![0x7F]);
        assert_eq!(descriptor_length(128), vec![0x81, 0x00]);
        assert_eq!(descriptor_length(300), vec![0x82, 0x2C]);
        assert_eq!(descriptor_length(16_384), vec![0x81, 0x80, 0x00]);
    }

    #[test]
    fn esds_embeds_the_audio_specific_config() {
        let esds = esds_box(2, &[0x11, 0x90], 160_000);
        assert_eq!(&esds[4..8], b"esds");
        let tail = [0x05, 0x02, 0x11, 0x90, 0x06, 0x01, 0x02];
        assert!(esds.ends_with(&tail));
        assert_eq!(esds[12], TAG_ES_DESCRIPTOR);
    }

    #[test]
    fn mp4a_entry_declares_channels_and_rate() {
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
            audio_specific_config: vec![0x11, 0x90],
            priming_samples: 0,
        };
        let entry = mp4a_entry(2, &format).unwrap();
        assert_eq!(&entry[4..8], b"mp4a");
        assert_eq!(&entry[8 + 16..8 + 18], &[0, 2]);
        assert_eq!(&entry[8 + 24..8 + 28], &(48_000u32 << 16).to_be_bytes());
    }

    #[test]
    fn mp4a_entry_rejects_missing_config() {
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
            audio_specific_config: vec![],
            priming_samples: 0,
        };
        assert!(mp4a_entry(1, &format).is_err());
    }

    #[test]
    fn avc1_entry_rejects_oversized_dimensions_and_bad_parameter_sets() {
        let mut format = VideoFormat {
            width: 70_000,
            height: 10,
            sps: vec![0x67, 0x42, 0x00, 0x1E],
            pps: vec![0x68, 0xCE],
        };
        assert!(matches!(avc1_entry(&format), Err(Mp4Error::OutOfRange(_))));
        format.width = 10;
        assert!(avc1_entry(&format).is_ok());
        format.pps.clear();
        assert!(matches!(avc1_entry(&format), Err(Mp4Error::InvalidPps(_))));
    }

    #[test]
    fn avc1_entry_has_the_fixed_visual_layout() {
        let format = VideoFormat {
            width: 1920,
            height: 1080,
            sps: vec![0x67, 0x42, 0x00, 0x1E],
            pps: vec![0x68, 0xCE],
        };
        let entry = avc1_entry(&format).unwrap();
        assert_eq!(&entry[4..8], b"avc1");
        assert_eq!(&entry[8 + 24..8 + 28], &[0x07, 0x80, 0x04, 0x38]);
        let avcc = entry.windows(4).position(|w| w == b"avcC");
        assert!(avcc.is_some());
    }
}
