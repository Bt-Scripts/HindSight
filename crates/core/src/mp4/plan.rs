use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::error::Mp4Error;
use super::join::join;
use crate::buffer::error::BufferError;
use crate::buffer::index::{AudioFormat, ChunkIndex, ChunkKey, SampleEntry, TrackId, VideoFormat};
use crate::buffer::layout::{ChunkFile, chunk_path, read_index};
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
    pub segments: usize,
    pub created_unix_secs: u64,
    pub audio_names: Vec<String>,
    pub source_file: Option<PathBuf>,
    pub audio_file: Option<PathBuf>,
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
        check_consistency(&indexes)?;
        let joined = join(&indexes)?;
        Ok(ClipPlan {
            dir: dir.to_path_buf(),
            video: first.video.clone(),
            audio: first.audio.clone(),
            chunks: joined.chunks,
            clip_start: joined.clip_start,
            clip_end: joined.clip_end,
            segments: joined.segments,
            created_unix_secs: unix_now(),
            audio_names: Vec::new(),
            source_file: None,
            audio_file: None,
        })
    }

    pub fn file_for(&self, key: ChunkKey, track: TrackId) -> PathBuf {
        let audio_file = self.audio_file.as_ref().filter(|_| track != TrackId::Video);
        match audio_file.or(self.source_file.as_ref()) {
            Some(file) => file.clone(),
            None => chunk_path(&self.dir, key, ChunkFile::for_track(track)),
        }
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

fn check_consistency(indexes: &[ChunkIndex]) -> Result<(), Mp4Error> {
    let first = &indexes[0];
    match indexes.iter().find(|index| !index.same_format(first)) {
        Some(changed) => Err(Mp4Error::FormatChange(changed.key())),
        None => Ok(()),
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
    fn compatible_epochs_are_joined_and_format_changes_rejected() {
        let mut other_epoch = index(1, 60);
        other_epoch.epoch = 2;
        let joined =
            ClipPlan::from_indexes(vec![index(0, 0), other_epoch], Path::new("d")).unwrap();
        assert_eq!(joined.segments, 2);
        assert_eq!(joined.duration_100ns(), 4_000_000);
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
