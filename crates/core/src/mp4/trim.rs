use std::fs::{self, File, FileTimes};
use std::os::windows::fs::FileTimesExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::error::Mp4Error;
use super::plan::{ClipPlan, PlannedChunk};
use super::read::{SourceClip, read_clip};
use super::writer::{ClipStats, write_clip};
use crate::buffer::index::{ChunkKey, SampleEntry, TrackId};

const TRIM_SUFFIX: &str = "trimmed";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrimRange {
    pub start_100ns: i64,
    pub end_100ns: i64,
}

pub fn trim_clip(source: &Path, dest: &Path, range: TrimRange) -> Result<ClipStats, Mp4Error> {
    if range.end_100ns <= range.start_100ns {
        return Err(Mp4Error::EmptySelection);
    }
    let metadata = fs::metadata(source).map_err(Mp4Error::io(source))?;
    let created = metadata.created().or_else(|_| metadata.modified()).ok();
    let replacing = same_file(source, dest);
    let clip = read_clip(source)?;
    let plan = trim_plan(&clip, source, range)?.with_created_unix_secs(unix_secs(created));
    let stats = write_clip(&plan, dest)?;
    if replacing && let Some(created) = created {
        keep_created(dest, created)?;
    }
    Ok(stats)
}

pub fn trimmed_path(source: &Path) -> PathBuf {
    let dir = source.parent().unwrap_or(Path::new(""));
    let stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let candidate = |n: u32| match n {
        1 => dir.join(format!("{stem} {TRIM_SUFFIX}.mp4")),
        n => dir.join(format!("{stem} {TRIM_SUFFIX} {n}.mp4")),
    };
    (1..10_000).map(candidate).find(|path| !path.exists()).unwrap_or_else(|| candidate(1))
}

pub fn trim_plan(clip: &SourceClip, source: &Path, range: TrimRange) -> Result<ClipPlan, Mp4Error> {
    let video = keep_video(&clip.video_samples, range)?;
    let clip_start = video.first().map(|s| s.pts).ok_or(Mp4Error::EmptySelection)?;
    let clip_end = video.last().map(SampleEntry::end_pts).ok_or(Mp4Error::EmptySelection)?;
    let audio: Vec<Vec<SampleEntry>> = clip
        .audio_samples
        .iter()
        .map(|track| {
            track
                .iter()
                .filter(|s| s.end_pts() > clip_start && s.pts < clip_end)
                .copied()
                .collect()
        })
        .collect();
    let chunks = contiguous_runs(&video, &audio);
    Ok(ClipPlan {
        dir: source.parent().unwrap_or(Path::new("")).to_path_buf(),
        video: clip.video.clone(),
        audio: clip.audio.clone(),
        chunks,
        clip_start,
        clip_end,
        segments: 1,
        created_unix_secs: 0,
        audio_names: clip.audio_names.clone(),
        source_file: Some(source.to_path_buf()),
        audio_file: None,
    })
}

fn keep_video(samples: &[SampleEntry], range: TrimRange) -> Result<Vec<SampleEntry>, Mp4Error> {
    let base = samples.first().map(|s| s.pts).ok_or(Mp4Error::EmptySelection)?;
    let start = base.saturating_add(range.start_100ns);
    let end = base.saturating_add(range.end_100ns);
    let first = samples
        .iter()
        .rposition(|s| s.keyframe && s.pts <= start)
        .or_else(|| samples.iter().position(|s| s.keyframe))
        .ok_or(Mp4Error::FirstSampleNotKeyframe)?;
    let kept: Vec<SampleEntry> = samples[first..].iter().take_while(|s| s.pts < end).copied().collect();
    if kept.is_empty() { Err(Mp4Error::EmptySelection) } else { Ok(kept) }
}

pub(super) fn contiguous_runs(video: &[SampleEntry], audio: &[Vec<SampleEntry>]) -> Vec<PlannedChunk> {
    let mut all: Vec<SampleEntry> = video.iter().chain(audio.iter().flatten()).copied().collect();
    all.sort_by_key(|s| s.offset);
    let mut chunks: Vec<PlannedChunk> = Vec::new();
    let mut previous: Option<SampleEntry> = None;
    for sample in all {
        let continues =
            previous.is_some_and(|p| p.track == sample.track && p.offset + u64::from(p.size) == sample.offset);
        if !continues {
            chunks.push(PlannedChunk {
                key: ChunkKey { epoch: 0, seq: chunks.len() as u64 },
                video: Vec::new(),
                audio: vec![Vec::new(); audio.len()],
            });
        }
        if let Some(chunk) = chunks.last_mut() {
            match sample.track {
                TrackId::Video => chunk.video.push(sample),
                TrackId::Audio(n) => chunk.audio[usize::from(n)].push(sample),
            }
        }
        previous = Some(sample);
    }
    chunks
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn keep_created(path: &Path, created: SystemTime) -> Result<(), Mp4Error> {
    let file = File::options().write(true).open(path).map_err(Mp4Error::io(path))?;
    file.set_times(FileTimes::new().set_created(created)).map_err(Mp4Error::io(path))
}

pub(super) fn unix_secs(time: Option<SystemTime>) -> u64 {
    time.unwrap_or_else(SystemTime::now)
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
