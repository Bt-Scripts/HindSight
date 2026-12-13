use super::*;

pub(super) fn sample_index() -> ChunkIndex {
    ChunkIndex {
        epoch: 3,
        seq: 77,
        start_pts: 1_000,
        end_pts: 40_000,
        video: VideoFormat {
            width: 1920,
            height: 1080,
            sps: vec![0x67, 0x64, 0x00, 0x28],
            pps: vec![0x68, 0xEE, 0x3C],
        },
        audio: vec![
            AudioFormat {
                sample_rate: 48_000,
                channels: 2,
                audio_specific_config: vec![0x11, 0x90],
                priming_samples: 1024,
            },
            AudioFormat {
                sample_rate: 48_000,
                channels: 1,
                audio_specific_config: vec![0x11, 0x88],
                priming_samples: 2048,
            },
        ],
        samples: vec![
            SampleEntry {
                track: TrackId::Video,
                offset: 0,
                size: 4000,
                pts: 1_000,
                duration: 166_667,
                keyframe: true,
            },
            SampleEntry {
                track: TrackId::Audio(0),
                offset: 0,
                size: 300,
                pts: -5,
                duration: 213_333,
                keyframe: false,
            },
            SampleEntry {
                track: TrackId::Audio(1),
                offset: u64::MAX - 1,
                size: u32::MAX,
                pts: i64::MIN,
                duration: u32::MAX,
                keyframe: true,
            },
        ],
    }
}

#[test]
fn round_trips() {
    let index = sample_index();
    let bytes = index.encode().unwrap();
    assert_eq!(ChunkIndex::decode(&bytes).unwrap(), index);
}

#[test]
fn round_trips_without_samples_or_audio() {
    let mut index = sample_index();
    index.samples.clear();
    index.audio.clear();
    let bytes = index.encode().unwrap();
    assert_eq!(ChunkIndex::decode(&bytes).unwrap(), index);
}

#[test]
fn every_truncation_is_an_error() {
    let bytes = sample_index().encode().unwrap();
    for len in 0..bytes.len() {
        assert!(ChunkIndex::decode(&bytes[..len]).is_err(), "len {len}");
    }
}

#[test]
fn every_single_bit_flip_is_an_error() {
    let bytes = sample_index().encode().unwrap();
    for byte in 0..bytes.len() {
        for bit in 0..8 {
            let mut broken = bytes.clone();
            broken[byte] ^= 1 << bit;
            assert!(
                ChunkIndex::decode(&broken).is_err(),
                "byte {byte} bit {bit}"
            );
        }
    }
}

#[test]
fn rejects_bad_magic_and_version() {
    let mut bytes = sample_index().encode().unwrap();
    bytes[0] = b'X';
    assert_eq!(ChunkIndex::decode(&bytes), Err(IndexError::BadMagic));
    let mut bytes = sample_index().encode().unwrap();
    bytes[4] = 9;
    assert_eq!(
        ChunkIndex::decode(&bytes),
        Err(IndexError::UnsupportedVersion(9))
    );
}

#[test]
fn rejects_trailing_bytes() {
    let mut bytes = sample_index().encode().unwrap();
    bytes.push(0);
    assert!(ChunkIndex::decode(&bytes).is_err());
}

#[test]
fn rejects_corrupted_payload_with_checksum_error() {
    let mut bytes = sample_index().encode().unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    assert_eq!(ChunkIndex::decode(&bytes), Err(IndexError::BadChecksum));
}

#[test]
fn rejects_huge_sample_count_without_allocating() {
    let mut index = sample_index();
    index.samples.clear();
    let mut bytes = index.encode().unwrap();
    let count_pos = bytes.len() - CRC_LEN - 4;
    bytes[count_pos..count_pos + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let checksum = crc32(&bytes[..bytes.len() - CRC_LEN]);
    let tail = bytes.len() - CRC_LEN;
    bytes[tail..].copy_from_slice(&checksum.to_le_bytes());
    assert_eq!(ChunkIndex::decode(&bytes), Err(IndexError::Truncated));
}

#[test]
fn rejects_sample_for_missing_audio_track() {
    let mut index = sample_index();
    index.audio.truncate(1);
    let bytes = index.encode().unwrap();
    assert!(matches!(
        ChunkIndex::decode(&bytes),
        Err(IndexError::Invalid(_))
    ));
}

#[test]
fn rejects_inverted_time_range() {
    let mut index = sample_index();
    index.end_pts = index.start_pts - 1;
    let bytes = index.encode().unwrap();
    assert!(matches!(
        ChunkIndex::decode(&bytes),
        Err(IndexError::Invalid(_))
    ));
}

#[test]
fn rejects_oversized_parameter_sets_on_encode() {
    let mut index = sample_index();
    index.video.sps = vec![0; 70_000];
    assert_eq!(index.encode(), Err(IndexError::TooLarge("sps")));
}

#[test]
fn rejects_too_many_audio_tracks_on_encode() {
    let mut index = sample_index();
    let extra = index.audio[0].clone();
    index.audio.push(extra);
    assert!(index.encode().is_err());
}

#[test]
fn garbage_never_panics() {
    let mut seed = 0x1234_5678_u32;
    for len in 0..200 {
        let garbage: Vec<u8> = (0..len)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        assert!(ChunkIndex::decode(&garbage).is_err());
    }
}
