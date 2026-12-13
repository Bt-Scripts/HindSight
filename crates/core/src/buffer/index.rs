pub mod codec;
pub mod crc32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TrackId {
    Video,
    Audio(u8),
}

impl TrackId {
    pub fn code(self) -> u8 {
        match self {
            TrackId::Video => 0,
            TrackId::Audio(n) => n.saturating_add(1),
        }
    }

    pub fn from_code(code: u8) -> TrackId {
        match code {
            0 => TrackId::Video,
            n => TrackId::Audio(n - 1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChunkKey {
    pub epoch: u32,
    pub seq: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkMeta {
    pub key: ChunkKey,
    pub start_pts: i64,
    pub end_pts: i64,
    pub format: u64,
}

impl ChunkMeta {
    pub fn duration(&self) -> i64 {
        self.end_pts.saturating_sub(self.start_pts).max(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleEntry {
    pub track: TrackId,
    pub offset: u64,
    pub size: u32,
    pub pts: i64,
    pub duration: u32,
    pub keyframe: bool,
}

impl SampleEntry {
    pub fn end_pts(&self) -> i64 {
        self.pts.saturating_add(i64::from(self.duration))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoFormat {
    pub width: u32,
    pub height: u32,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub audio_specific_config: Vec<u8>,
    pub priming_samples: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkIndex {
    pub epoch: u32,
    pub seq: u64,
    pub start_pts: i64,
    pub end_pts: i64,
    pub video: VideoFormat,
    pub audio: Vec<AudioFormat>,
    pub samples: Vec<SampleEntry>,
}

impl ChunkIndex {
    pub fn key(&self) -> ChunkKey {
        ChunkKey {
            epoch: self.epoch,
            seq: self.seq,
        }
    }

    pub fn meta(&self) -> ChunkMeta {
        ChunkMeta {
            key: self.key(),
            start_pts: self.start_pts,
            end_pts: self.end_pts,
            format: format_fingerprint(&self.video, &self.audio),
        }
    }

    pub fn same_format(&self, other: &ChunkIndex) -> bool {
        self.video == other.video && self.audio == other.audio
    }

    pub fn track_samples(&self, track: TrackId) -> impl Iterator<Item = &SampleEntry> {
        self.samples.iter().filter(move |s| s.track == track)
    }

    pub fn track_bytes(&self, track: TrackId) -> u64 {
        self.track_samples(track).map(|s| u64::from(s.size)).sum()
    }
}

const FNV_OFFSET: u64 = 0xCBF2_9CE4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;

fn fnv(hash: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(hash, |h, &b| (h ^ u64::from(b)).wrapping_mul(FNV_PRIME))
}

fn fnv_field(hash: u64, bytes: &[u8]) -> u64 {
    fnv(fnv(hash, &(bytes.len() as u64).to_le_bytes()), bytes)
}

pub fn format_fingerprint(video: &VideoFormat, audio: &[AudioFormat]) -> u64 {
    let mut hash = fnv(FNV_OFFSET, &video.width.to_le_bytes());
    hash = fnv(hash, &video.height.to_le_bytes());
    hash = fnv_field(hash, &video.sps);
    hash = fnv_field(hash, &video.pps);
    hash = fnv(hash, &(audio.len() as u64).to_le_bytes());
    audio.iter().fold(hash, |h, format| {
        let h = fnv(h, &format.sample_rate.to_le_bytes());
        let h = fnv(h, &format.channels.to_le_bytes());
        let h = fnv(h, &format.priming_samples.to_le_bytes());
        fnv_field(h, &format.audio_specific_config)
    })
}

pub fn video_span(samples: &[SampleEntry]) -> Option<(i64, i64)> {
    let mut video = samples.iter().filter(|s| s.track == TrackId::Video);
    let first = video.next()?;
    let end = video
        .next_back()
        .map_or(first.end_pts(), SampleEntry::end_pts);
    Some((first.pts, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(track: TrackId, pts: i64, size: u32) -> SampleEntry {
        SampleEntry {
            track,
            offset: 0,
            size,
            pts,
            duration: 10,
            keyframe: false,
        }
    }

    #[test]
    fn track_code_round_trips() {
        for track in [TrackId::Video, TrackId::Audio(0), TrackId::Audio(1)] {
            assert_eq!(TrackId::from_code(track.code()), track);
        }
    }

    #[test]
    fn video_span_covers_first_to_last_end() {
        let samples = [
            sample(TrackId::Audio(0), 0, 1),
            sample(TrackId::Video, 100, 1),
            sample(TrackId::Video, 110, 1),
            sample(TrackId::Audio(0), 500, 1),
        ];
        assert_eq!(video_span(&samples), Some((100, 120)));
    }

    #[test]
    fn video_span_of_single_sample() {
        assert_eq!(video_span(&[sample(TrackId::Video, 7, 1)]), Some((7, 17)));
    }

    #[test]
    fn video_span_is_none_without_video() {
        assert_eq!(video_span(&[sample(TrackId::Audio(0), 7, 1)]), None);
        assert_eq!(video_span(&[]), None);
    }

    fn video_format(sps: &[u8]) -> VideoFormat {
        VideoFormat {
            width: 1280,
            height: 720,
            sps: sps.to_vec(),
            pps: vec![0x68, 0xCE],
        }
    }

    fn audio_format(rate: u32) -> AudioFormat {
        AudioFormat {
            sample_rate: rate,
            channels: 2,
            audio_specific_config: vec![0x11, 0x90],
            priming_samples: 0,
        }
    }

    #[test]
    fn fingerprint_is_stable_and_sensitive_to_every_field() {
        let base = format_fingerprint(&video_format(&[0x67, 1]), &[audio_format(48_000)]);
        assert_eq!(
            base,
            format_fingerprint(&video_format(&[0x67, 1]), &[audio_format(48_000)])
        );
        let variants = [
            format_fingerprint(&video_format(&[0x67, 2]), &[audio_format(48_000)]),
            format_fingerprint(&video_format(&[0x67, 1]), &[audio_format(44_100)]),
            format_fingerprint(&video_format(&[0x67, 1]), &[]),
            format_fingerprint(
                &video_format(&[0x67, 1]),
                &[audio_format(48_000), audio_format(48_000)],
            ),
            format_fingerprint(
                &VideoFormat {
                    width: 1920,
                    ..video_format(&[0x67, 1])
                },
                &[audio_format(48_000)],
            ),
        ];
        assert!(variants.iter().all(|v| *v != base));
    }

    #[test]
    fn fingerprint_separates_sps_and_pps_boundaries() {
        let a = VideoFormat {
            sps: vec![1, 2],
            pps: vec![3],
            ..video_format(&[])
        };
        let b = VideoFormat {
            sps: vec![1],
            pps: vec![2, 3],
            ..video_format(&[])
        };
        assert_ne!(format_fingerprint(&a, &[]), format_fingerprint(&b, &[]));
    }

    #[test]
    fn meta_duration_never_goes_negative() {
        let meta = ChunkMeta {
            key: ChunkKey { epoch: 1, seq: 0 },
            start_pts: 50,
            end_pts: 20,
            format: 0,
        };
        assert_eq!(meta.duration(), 0);
    }

    #[test]
    fn track_bytes_sums_one_track() {
        let index = ChunkIndex {
            epoch: 1,
            seq: 2,
            start_pts: 0,
            end_pts: 10,
            video: VideoFormat {
                width: 1,
                height: 1,
                sps: vec![],
                pps: vec![],
            },
            audio: vec![],
            samples: vec![
                sample(TrackId::Video, 0, 5),
                sample(TrackId::Video, 10, 6),
                sample(TrackId::Audio(0), 0, 100),
            ],
        };
        assert_eq!(index.track_bytes(TrackId::Video), 11);
        assert_eq!(index.track_bytes(TrackId::Audio(0)), 100);
        assert_eq!(index.key(), ChunkKey { epoch: 1, seq: 2 });
        assert_eq!(index.meta().end_pts, 10);
    }
}
