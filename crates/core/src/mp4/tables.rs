use std::path::PathBuf;

use super::error::Mp4Error;
use super::plan::ClipPlan;
use super::timing::{MOVIE_TIMESCALE, sample_deltas, ticks_to_movie, to_ticks};
use crate::buffer::index::{SampleEntry, TrackId};
use crate::buffer::layout::{ChunkFile, chunk_path};

pub const VIDEO_TIMESCALE: u32 = 90_000;
pub const EMPTY_EDIT: i64 = -1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub samples: u32,
    pub offset: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edit {
    pub segment_duration: u64,
    pub media_time: i64,
}

#[derive(Clone, Debug)]
pub struct TrackPlan {
    pub kind: TrackKind,
    pub track_id: u32,
    pub timescale: u32,
    pub sizes: Vec<u32>,
    pub deltas: Vec<u32>,
    pub sync: Vec<u32>,
    pub runs: Vec<Run>,
    pub media_duration: u64,
    pub edits: Vec<Edit>,
}

impl TrackPlan {
    pub fn presentation_duration(&self) -> u64 {
        self.edits.iter().map(|e| e.segment_duration).sum()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyRun {
    pub path: PathBuf,
    pub offset: u64,
    pub len: u64,
}

#[derive(Clone, Debug)]
pub struct Layout {
    pub tracks: Vec<TrackPlan>,
    pub copies: Vec<CopyRun>,
    pub payload_len: u64,
}

struct Timing {
    deltas: Vec<u32>,
    media_duration: u64,
    edits: Vec<Edit>,
}

fn slot_samples(plan: &ClipPlan, slot: usize) -> Vec<SampleEntry> {
    plan.chunks
        .iter()
        .flat_map(|chunk| chunk.slot(slot).iter().copied())
        .collect()
}

fn media_deltas(samples: &[SampleEntry], timescale: u32) -> Result<(Vec<u32>, u64), Mp4Error> {
    let pairs: Vec<(i64, u32)> = samples.iter().map(|s| (s.pts, s.duration)).collect();
    let deltas = sample_deltas(&pairs, timescale)?;
    let total = deltas.iter().map(|&d| u64::from(d)).sum();
    Ok((deltas, total))
}

fn video_timing(samples: &[SampleEntry]) -> Result<Option<Timing>, Mp4Error> {
    if samples.is_empty() {
        return Ok(None);
    }
    let (deltas, media_duration) = media_deltas(samples, VIDEO_TIMESCALE)?;
    let segment = ticks_to_movie(to_i64(media_duration)?, VIDEO_TIMESCALE);
    let edits = vec![Edit {
        segment_duration: to_u64(segment)?,
        media_time: 0,
    }];
    Ok(Some(Timing {
        deltas,
        media_duration,
        edits,
    }))
}

fn audio_timing(
    plan: &ClipPlan,
    format_index: usize,
    samples: &[SampleEntry],
) -> Result<Option<Timing>, Mp4Error> {
    let (Some(first), Some(format)) = (samples.first(), plan.audio.get(format_index)) else {
        return Ok(None);
    };
    let rate = format.sample_rate;
    let (deltas, media_duration) = media_deltas(samples, rate)?;
    let lead = first.pts - plan.clip_start;
    let priming = i64::from(format.priming_samples);
    let (empty_ms, media_time) = if lead >= 0 {
        (to_ticks(lead, MOVIE_TIMESCALE), priming)
    } else {
        (0, priming.saturating_add(to_ticks(-lead, rate)))
    };
    let remaining = to_i64(media_duration)?.saturating_sub(media_time);
    let segment = ticks_to_movie(remaining, rate);
    if remaining <= 0 || segment <= 0 {
        return Ok(None);
    }
    let mut edits = Vec::with_capacity(2);
    if empty_ms > 0 {
        edits.push(Edit {
            segment_duration: to_u64(empty_ms)?,
            media_time: EMPTY_EDIT,
        });
    }
    edits.push(Edit {
        segment_duration: to_u64(segment)?,
        media_time,
    });
    Ok(Some(Timing {
        deltas,
        media_duration,
        edits,
    }))
}

fn to_i64(value: u64) -> Result<i64, Mp4Error> {
    i64::try_from(value).map_err(|_| Mp4Error::OutOfRange("duration"))
}

fn to_u64(value: i64) -> Result<u64, Mp4Error> {
    u64::try_from(value).map_err(|_| Mp4Error::OutOfRange("duration"))
}

fn slot_timing(
    plan: &ClipPlan,
    slot: usize,
    samples: &[SampleEntry],
) -> Result<Option<Timing>, Mp4Error> {
    match slot {
        0 => video_timing(samples),
        n => audio_timing(plan, n - 1, samples),
    }
}

pub fn build_layout(plan: &ClipPlan) -> Result<Layout, Mp4Error> {
    let slot_count = 1 + plan.audio.len();
    let mut timings = Vec::with_capacity(slot_count);
    let mut all_samples = Vec::with_capacity(slot_count);
    for slot in 0..slot_count {
        let samples = slot_samples(plan, slot);
        timings.push(slot_timing(plan, slot, &samples)?);
        all_samples.push(samples);
    }
    let (runs, copies, payload_len) = lay_out_runs(plan, &timings)?;
    let mut tracks = Vec::new();
    let parts = timings.into_iter().zip(all_samples).zip(runs).enumerate();
    for (slot, ((timing, samples), run_list)) in parts {
        let Some(timing) = timing else { continue };
        let kind = if slot == 0 {
            TrackKind::Video
        } else {
            TrackKind::Audio(slot - 1)
        };
        tracks.push(TrackPlan {
            kind,
            track_id: tracks.len() as u32 + 1,
            timescale: if slot == 0 {
                VIDEO_TIMESCALE
            } else {
                plan.audio[slot - 1].sample_rate
            },
            sizes: samples.iter().map(|s| s.size).collect(),
            sync: sync_points(&samples),
            deltas: timing.deltas,
            runs: run_list,
            media_duration: timing.media_duration,
            edits: timing.edits,
        });
    }
    equalize_audio_lengths(&mut tracks);
    Ok(Layout {
        tracks,
        copies,
        payload_len,
    })
}

pub fn equalize_audio_lengths(tracks: &mut [TrackPlan]) {
    let is_audio = |t: &TrackPlan| matches!(t.kind, TrackKind::Audio(_));
    let Some(shortest) = tracks.iter().filter(|t| is_audio(t)).map(TrackPlan::presentation_duration).min() else {
        return;
    };
    for track in tracks.iter_mut().filter(|t| is_audio(t)) {
        let excess = track.presentation_duration() - shortest;
        if let Some(last) = track.edits.last_mut() {
            last.segment_duration = last.segment_duration.saturating_sub(excess);
        }
    }
}

fn sync_points(samples: &[SampleEntry]) -> Vec<u32> {
    if samples.first().map(|s| s.track) != Some(TrackId::Video) {
        return Vec::new();
    }
    samples
        .iter()
        .enumerate()
        .filter(|(_, s)| s.keyframe)
        .map(|(n, _)| n as u32 + 1)
        .collect()
}

type RunLayout = (Vec<Vec<Run>>, Vec<CopyRun>, u64);

fn lay_out_runs(plan: &ClipPlan, timings: &[Option<Timing>]) -> Result<RunLayout, Mp4Error> {
    let mut runs: Vec<Vec<Run>> = vec![Vec::new(); timings.len()];
    let mut copies = Vec::new();
    let mut cursor = 0u64;
    for chunk in &plan.chunks {
        for (slot, (track, samples)) in chunk.slots().enumerate() {
            let Some(first) = samples.first() else {
                continue;
            };
            if timings[slot].is_none() {
                continue;
            }
            let len: u64 = samples.iter().map(|s| u64::from(s.size)).sum();
            let count =
                u32::try_from(samples.len()).map_err(|_| Mp4Error::OutOfRange("run length"))?;
            runs[slot].push(Run {
                samples: count,
                offset: cursor,
            });
            copies.push(CopyRun {
                path: plan
                    .source_file
                    .clone()
                    .unwrap_or_else(|| chunk_path(&plan.dir, chunk.key, ChunkFile::for_track(track))),
                offset: first.offset,
                len,
            });
            cursor += len;
        }
    }
    Ok((runs, copies, cursor))
}

#[cfg(test)]
mod tests;
