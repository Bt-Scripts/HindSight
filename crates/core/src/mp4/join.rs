use super::error::Mp4Error;
use super::plan::PlannedChunk;
use crate::buffer::error::BufferError;
use crate::buffer::index::{ChunkIndex, ChunkKey, SampleEntry, TrackId, video_span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AudioEdge {
    Straddle,
    AtOrAfter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    start: i64,
    end: i64,
    edge: AudioEdge,
    offset: i64,
}

impl Window {
    fn keeps(&self, sample: &SampleEntry) -> bool {
        let after_start = match self.edge {
            AudioEdge::Straddle => sample.end_pts() > self.start,
            AudioEdge::AtOrAfter => sample.pts >= self.start,
        };
        after_start && sample.pts < self.end
    }

    fn shift(&self, sample: &SampleEntry) -> SampleEntry {
        SampleEntry {
            pts: sample.pts.saturating_sub(self.offset),
            ..*sample
        }
    }

    fn shifted_end(&self) -> i64 {
        self.end.saturating_sub(self.offset)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Joined {
    pub chunks: Vec<PlannedChunk>,
    pub clip_start: i64,
    pub clip_end: i64,
    pub segments: usize,
}

pub fn starts_segment(previous: &ChunkIndex, next: &ChunkIndex) -> bool {
    previous.epoch != next.epoch || previous.seq.checked_add(1) != Some(next.seq)
}

pub fn join(sorted: &[ChunkIndex]) -> Result<Joined, Mp4Error> {
    let mut chunks = Vec::with_capacity(sorted.len());
    let mut bounds: Option<(i64, i64)> = None;
    let mut segments = 0;
    for segment in sorted.chunk_by(|a, b| !starts_segment(a, b)) {
        let window = segment_window(segment, bounds.map(|(_, end)| end))?;
        for index in segment {
            chunks.push(plan_chunk(index, &window)?);
        }
        let start = bounds.map_or(window.start, |(start, _)| start);
        bounds = Some((start, window.shifted_end()));
        segments += 1;
    }
    let (clip_start, clip_end) = bounds.ok_or(Mp4Error::EmptySelection)?;
    Ok(Joined {
        chunks,
        clip_start,
        clip_end,
        segments,
    })
}

fn segment_window(segment: &[ChunkIndex], cursor: Option<i64>) -> Result<Window, Mp4Error> {
    let first = segment.first().ok_or(Mp4Error::EmptySelection)?;
    let last = segment.last().ok_or(Mp4Error::EmptySelection)?;
    check_first_keyframe(first)?;
    let (start, _) = video_bounds(first)?;
    let (_, end) = video_bounds(last)?;
    Ok(match cursor {
        None => Window {
            start,
            end,
            edge: AudioEdge::Straddle,
            offset: 0,
        },
        Some(cursor) => Window {
            start,
            end,
            edge: AudioEdge::AtOrAfter,
            offset: start.saturating_sub(cursor),
        },
    })
}

fn video_bounds(index: &ChunkIndex) -> Result<(i64, i64), Mp4Error> {
    video_span(&index.samples).ok_or(Mp4Error::ChunkWithoutVideo(index.key()))
}

fn check_first_keyframe(first: &ChunkIndex) -> Result<(), Mp4Error> {
    let is_keyframe = first
        .track_samples(TrackId::Video)
        .next()
        .is_some_and(|s| s.keyframe);
    if is_keyframe {
        Ok(())
    } else {
        Err(Mp4Error::FirstSampleNotKeyframe)
    }
}

fn plan_chunk(index: &ChunkIndex, window: &Window) -> Result<PlannedChunk, Mp4Error> {
    let key = index.key();
    video_bounds(index)?;
    let video: Vec<SampleEntry> = index
        .track_samples(TrackId::Video)
        .map(|s| window.shift(s))
        .collect();
    check_contiguous(key, TrackId::Video, &video)?;
    if let Some(unknown) = unknown_audio_track(index) {
        return Err(BufferError::UnknownTrack(unknown).into());
    }
    let audio = (0..index.audio.len())
        .map(|n| planned_audio(index, TrackId::Audio(n as u8), window))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PlannedChunk { key, video, audio })
}

fn planned_audio(
    index: &ChunkIndex,
    track: TrackId,
    window: &Window,
) -> Result<Vec<SampleEntry>, Mp4Error> {
    let kept: Vec<SampleEntry> = index
        .track_samples(track)
        .filter(|s| window.keeps(s))
        .map(|s| window.shift(s))
        .collect();
    check_contiguous(index.key(), track, &kept)?;
    Ok(kept)
}

fn unknown_audio_track(index: &ChunkIndex) -> Option<TrackId> {
    index
        .samples
        .iter()
        .map(|s| s.track)
        .find(|track| match track {
            TrackId::Video => false,
            TrackId::Audio(n) => usize::from(*n) >= index.audio.len(),
        })
}

fn check_contiguous(
    key: ChunkKey,
    track: TrackId,
    samples: &[SampleEntry],
) -> Result<(), Mp4Error> {
    let contiguous = samples
        .windows(2)
        .all(|pair| pair[0].offset.checked_add(u64::from(pair[0].size)) == Some(pair[1].offset));
    if contiguous {
        Ok(())
    } else {
        Err(Mp4Error::NonContiguous(key, track))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4::fixtures::{audio_format, video_format};

    const SECOND: i64 = 10_000_000;
    const FRAME: u32 = 1_000_000;
    const AAC: u32 = 213_333;

    fn sample(track: TrackId, offset: u64, pts: i64, duration: u32, key: bool) -> SampleEntry {
        SampleEntry {
            track,
            offset,
            size: 10,
            pts,
            duration,
            keyframe: key,
        }
    }

    fn chunk(epoch: u32, seq: u64, start: i64, audio_lead: i64) -> ChunkIndex {
        let mut samples = vec![
            sample(TrackId::Video, 0, start, FRAME, true),
            sample(TrackId::Video, 10, start + i64::from(FRAME), FRAME, false),
        ];
        let first_audio = start + audio_lead;
        samples.extend((0..12).map(|n| {
            let pts = first_audio + n * i64::from(AAC);
            sample(TrackId::Audio(0), n as u64 * 10, pts, AAC, false)
        }));
        ChunkIndex {
            epoch,
            seq,
            start_pts: start,
            end_pts: start + 2 * i64::from(FRAME),
            video: video_format(),
            audio: vec![audio_format(0)],
            samples,
        }
    }

    #[test]
    fn single_segment_keeps_original_timestamps() {
        let joined = join(&[chunk(1, 0, 5 * SECOND, 0)]).unwrap();
        assert_eq!(joined.segments, 1);
        assert_eq!(joined.clip_start, 5 * SECOND);
        assert_eq!(joined.chunks[0].video[0].pts, 5 * SECOND);
    }

    #[test]
    fn later_epochs_are_shifted_onto_the_end_of_the_previous_one() {
        let joined = join(&[chunk(1, 0, 0, 0), chunk(2, 1, 100 * SECOND, 0)]).unwrap();
        assert_eq!(joined.segments, 2);
        assert_eq!(joined.chunks[1].video[0].pts, 2 * i64::from(FRAME));
        assert_eq!(joined.clip_end - joined.clip_start, 4 * i64::from(FRAME));
    }

    #[test]
    fn sequence_gaps_start_a_segment_too() {
        let joined = join(&[chunk(1, 0, 0, 0), chunk(1, 2, 50 * SECOND, 0)]).unwrap();
        assert_eq!(joined.segments, 2);
        assert_eq!(joined.chunks[1].video[0].pts, 2 * i64::from(FRAME));
    }

    #[test]
    fn later_segments_drop_audio_before_their_first_idr() {
        let joined = join(&[chunk(1, 0, 0, 0), chunk(2, 1, 100 * SECOND, -50_000)]).unwrap();
        let audio = &joined.chunks[1].audio[0];
        let boundary = 2 * i64::from(FRAME);
        assert!(audio[0].pts >= boundary);
        assert!(audio[0].pts - boundary < i64::from(AAC));
        let video_pts = joined.chunks[1].video[0].pts;
        assert_eq!(video_pts, boundary);
    }

    #[test]
    fn first_segment_keeps_a_straddling_audio_frame() {
        let joined = join(&[chunk(1, 0, 0, -50_000)]).unwrap();
        assert_eq!(joined.chunks[0].audio[0][0].pts, -50_000);
    }

    #[test]
    fn audio_past_the_segment_video_end_is_dropped() {
        let joined = join(&[chunk(1, 0, 0, 0), chunk(2, 1, 100 * SECOND, 0)]).unwrap();
        let end = 2 * i64::from(FRAME);
        assert!(joined.chunks[0].audio[0].iter().all(|s| s.pts < end));
        assert_eq!(joined.chunks[0].audio[0].len(), 10);
    }

    #[test]
    fn each_segment_must_open_on_a_keyframe() {
        let mut broken = chunk(2, 1, 100 * SECOND, 0);
        broken.samples[0].keyframe = false;
        assert!(matches!(
            join(&[chunk(1, 0, 0, 0), broken]),
            Err(Mp4Error::FirstSampleNotKeyframe)
        ));
    }

    #[test]
    fn empty_input_is_rejected() {
        assert!(matches!(join(&[]), Err(Mp4Error::EmptySelection)));
    }
}
