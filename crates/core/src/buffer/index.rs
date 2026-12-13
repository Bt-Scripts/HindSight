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
        }
    }

    pub fn track_samples(&self, track: TrackId) -> impl Iterator<Item = &SampleEntry> {
        self.samples.iter().filter(move |s| s.track == track)
    }

    pub fn track_bytes(&self, track: TrackId) -> u64 {
        self.track_samples(track).map(|s| u64::from(s.size)).sum()
    }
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
