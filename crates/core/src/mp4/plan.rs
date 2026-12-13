use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::error::Mp4Error;
use crate::buffer::error::BufferError;
use crate::buffer::index::{
    AudioFormat, ChunkIndex, ChunkKey, SampleEntry, TrackId, VideoFormat, video_span,
};
use crate::buffer::layout::read_index;
use crate::buffer::select::Selection;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedChunk {
    pub key: ChunkKey,
    pub video: Vec<SampleEntry>,
    pub audio: Vec<Vec<SampleEntry>>,
}

impl PlannedChunk {
    pub fn slots(&self) -> impl Iterator<Item = (TrackId, &[SampleEntry])> {
        std::iter::once((TrackId::Video, self.video.as_slice())).chain(
            self.audio
                .iter()
                .enumerate()
                .map(|(n, samples)| (TrackId::Audio(n as u8), samples.as_slice())),
        )
    }

    pub fn slot(&self, slot: usize) -> &[SampleEntry] {
        match slot {
            0 => &self.video,
            n => self.audio.get(n - 1).map_or(&[], Vec::as_slice),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ClipPlan {
    pub dir: PathBuf,
    pub video: VideoFormat,
    pub audio: Vec<AudioFormat>,
    pub chunks: Vec<PlannedChunk>,
    pub clip_start: i64,
    pub clip_end: i64,
    pub created_unix_secs: u64,
    pub audio_names: Vec<String>,
}

impl ClipPlan {
    pub fn build(selection: &Selection, dir: &Path) -> Result<ClipPlan, Mp4Error> {
        let mut indexes = selection
            .sealed
            .iter()
            .map(|key| read_index(dir, *key))
            .collect::<Result<Vec<_>, BufferError>>()?;
        indexes.extend(selection.live.iter().cloned());
        ClipPlan::from_indexes(indexes, dir)
    }

    pub fn from_indexes(mut indexes: Vec<ChunkIndex>, dir: &Path) -> Result<ClipPlan, Mp4Error> {
        indexes.sort_by_key(ChunkIndex::key);
        let first = indexes.first().ok_or(Mp4Error::EmptySelection)?;
        let last = indexes.last().ok_or(Mp4Error::EmptySelection)?;
        check_consistency(&indexes)?;
        let (clip_start, _) = video_bounds(first)?;
        let (_, clip_end) = video_bounds(last)?;
        check_first_keyframe(first)?;
        let chunks = indexes
            .iter()
            .map(|index| plan_chunk(index, clip_start, clip_end))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ClipPlan {
            dir: dir.to_path_buf(),
            video: first.video.clone(),
            audio: first.audio.clone(),
            chunks,
            clip_start,
            clip_end,
            created_unix_secs: unix_now(),
            audio_names: Vec::new(),
        })
    }

    pub fn duration_100ns(&self) -> i64 {
        self.clip_end - self.clip_start
    }

    pub fn with_audio_names(mut self, names: Vec<String>) -> ClipPlan {
        self.audio_names = names;
        self
    }

    pub fn with_created_unix_secs(mut self, secs: u64) -> ClipPlan {
        self.created_unix_secs = secs;
        self
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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

fn check_consistency(indexes: &[ChunkIndex]) -> Result<(), Mp4Error> {
    let first = &indexes[0];
    for index in indexes {
        if index.epoch != first.epoch {
            return Err(Mp4Error::MixedEpochs);
        }
        if index.video != first.video || index.audio != first.audio {
            return Err(Mp4Error::FormatChange(index.key()));
        }
    }
    Ok(())
}

fn plan_chunk(
    index: &ChunkIndex,
    clip_start: i64,
    clip_end: i64,
) -> Result<PlannedChunk, Mp4Error> {
    let key = index.key();
    video_bounds(index)?;
    let video: Vec<SampleEntry> = index.track_samples(TrackId::Video).copied().collect();
    check_contiguous(key, TrackId::Video, &video)?;
    if let Some(unknown) = unknown_audio_track(index) {
        return Err(BufferError::UnknownTrack(unknown).into());
    }
    let mut audio = Vec::with_capacity(index.audio.len());
    for n in 0..index.audio.len() {
        let track = TrackId::Audio(n as u8);
        let kept: Vec<SampleEntry> = index
            .track_samples(track)
            .filter(|s| s.end_pts() > clip_start && s.pts < clip_end)
            .copied()
            .collect();
        check_contiguous(key, track, &kept)?;
        audio.push(kept);
    }
    Ok(PlannedChunk { key, video, audio })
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

    const SECOND: i64 = 10_000_000;

    fn format() -> (VideoFormat, Vec<AudioFormat>) {
        let video = VideoFormat {
            width: 16,
            height: 16,
            sps: vec![0x67, 0x42, 0, 0x1E],
            pps: vec![0x68, 0xCE],
        };
        let audio = vec![AudioFormat {
            sample_rate: 48_000,
            channels: 2,
            audio_specific_config: vec![0x11, 0x90],
            priming_samples: 1024,
        }];
        (video, audio)
    }

    fn entry(track: TrackId, offset: u64, pts: i64, duration: u32, keyframe: bool) -> SampleEntry {
        SampleEntry {
            track,
            offset,
            size: 10,
            pts,
            duration,
            keyframe,
        }
    }

    fn index(seq: u64, start_s: i64) -> ChunkIndex {
        let (video, audio) = format();
        let start = start_s * SECOND;
        let samples = vec![
            entry(TrackId::Video, 0, start, 1_000_000, true),
            entry(TrackId::Audio(0), 0, start - 100_000, 213_333, false),
            entry(TrackId::Audio(0), 10, start + 113_333, 213_333, false),
            entry(TrackId::Video, 10, start + 1_000_000, 1_000_000, false),
        ];
        ChunkIndex {
            epoch: 1,
            seq,
            start_pts: start,
            end_pts: start + 2_000_000,
            video,
            audio,
            samples,
        }
    }

    #[test]
    fn plans_bounds_from_first_and_last_video() {
        let plan = ClipPlan::from_indexes(vec![index(1, 2), index(0, 0)], Path::new("d")).unwrap();
        assert_eq!(plan.chunks[0].key.seq, 0);
        assert_eq!(
            (plan.clip_start, plan.clip_end),
            (0, 2 * SECOND + 2_000_000)
        );
        assert_eq!(plan.duration_100ns(), 2 * SECOND + 2_000_000);
    }

    #[test]
    fn audio_ending_before_clip_start_is_dropped_and_straddlers_kept() {
        let mut first = index(0, 0);
        first.samples[1] = entry(TrackId::Audio(0), 0, -300_000, 213_333, false);
        first.samples[2] = entry(TrackId::Audio(0), 10, -86_667, 213_333, false);
        let plan = ClipPlan::from_indexes(vec![first], Path::new("d")).unwrap();
        let kept = &plan.chunks[0].audio[0];
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].pts, -86_667);
    }

    #[test]
    fn audio_starting_after_clip_end_is_dropped() {
        let mut only = index(0, 0);
        only.samples
            .push(entry(TrackId::Audio(0), 20, 2_000_000, 213_333, false));
        let plan = ClipPlan::from_indexes(vec![only], Path::new("d")).unwrap();
        assert_eq!(plan.chunks[0].audio[0].len(), 2);
    }

    #[test]
    fn empty_input_is_an_error() {
        assert!(matches!(
            ClipPlan::from_indexes(vec![], Path::new("d")),
            Err(Mp4Error::EmptySelection)
        ));
    }

    #[test]
    fn first_sample_must_be_a_keyframe() {
        let mut broken = index(0, 0);
        broken.samples[0].keyframe = false;
        assert!(matches!(
            ClipPlan::from_indexes(vec![broken], Path::new("d")),
            Err(Mp4Error::FirstSampleNotKeyframe)
        ));
    }

    #[test]
    fn mixed_epochs_and_formats_are_rejected() {
        let mut other_epoch = index(1, 2);
        other_epoch.epoch = 2;
        assert!(matches!(
            ClipPlan::from_indexes(vec![index(0, 0), other_epoch], Path::new("d")),
            Err(Mp4Error::MixedEpochs)
        ));
        let mut other_format = index(1, 2);
        other_format.video.width = 32;
        assert!(matches!(
            ClipPlan::from_indexes(vec![index(0, 0), other_format], Path::new("d")),
            Err(Mp4Error::FormatChange(_))
        ));
    }

    #[test]
    fn chunk_without_video_is_rejected() {
        let mut empty = index(1, 2);
        empty.samples.retain(|s| s.track != TrackId::Video);
        assert!(matches!(
            ClipPlan::from_indexes(vec![index(0, 0), empty], Path::new("d")),
            Err(Mp4Error::ChunkWithoutVideo(_))
        ));
    }

    #[test]
    fn non_contiguous_samples_are_rejected() {
        let mut gap = index(0, 0);
        gap.samples[3].offset = 99;
        assert!(matches!(
            ClipPlan::from_indexes(vec![gap], Path::new("d")),
            Err(Mp4Error::NonContiguous(_, TrackId::Video))
        ));
    }

    #[test]
    fn samples_of_undeclared_audio_tracks_are_rejected() {
        let mut bad = index(0, 0);
        bad.samples.push(entry(TrackId::Audio(1), 0, 0, 1, false));
        assert!(matches!(
            ClipPlan::from_indexes(vec![bad], Path::new("d")),
            Err(Mp4Error::Buffer(BufferError::UnknownTrack(_)))
        ));
    }

    #[test]
    fn slots_enumerate_video_then_audio() {
        let plan = ClipPlan::from_indexes(vec![index(0, 0)], Path::new("d")).unwrap();
        let tracks: Vec<TrackId> = plan.chunks[0].slots().map(|(t, _)| t).collect();
        assert_eq!(tracks, vec![TrackId::Video, TrackId::Audio(0)]);
        assert_eq!(plan.chunks[0].slot(0).len(), 2);
        assert_eq!(plan.chunks[0].slot(1).len(), 2);
        assert!(plan.chunks[0].slot(5).is_empty());
    }
}
