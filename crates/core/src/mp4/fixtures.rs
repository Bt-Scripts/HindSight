use std::path::{Path, PathBuf};

use super::plan::ClipPlan;
use crate::buffer::chunk_writer::ChunkWriter;
use crate::buffer::index::{AudioFormat, ChunkIndex, TrackId, VideoFormat};

pub const SECOND: i64 = 10_000_000;
pub const FRAME_DURATION: u32 = 333_333;
pub const AUDIO_FRAME_DURATION: u32 = 213_333;
pub const HIGH_SPS: [u8; 26] = [
    0x67, 0x64, 0x00, 0x28, 0xAC, 0xD9, 0x40, 0x78, 0x02, 0x27, 0xE5, 0xC0, 0x44, 0x00, 0x00, 0x03,
    0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0xF0, 0x3C, 0x60, 0xC6,
];
pub const PPS: [u8; 4] = [0x68, 0xEE, 0x3C, 0x80];

pub fn video_format() -> VideoFormat {
    video_format_wide(1920)
}

pub fn video_format_wide(width: u32) -> VideoFormat {
    VideoFormat {
        width,
        height: 1080,
        sps: HIGH_SPS.to_vec(),
        pps: PPS.to_vec(),
    }
}

pub fn audio_format(priming: u32) -> AudioFormat {
    AudioFormat {
        sample_rate: 48_000,
        channels: 2,
        audio_specific_config: vec![0x11, 0x90],
        priming_samples: priming,
    }
}

pub fn empty_plan() -> ClipPlan {
    ClipPlan {
        dir: PathBuf::from("unused"),
        video: video_format(),
        audio: vec![audio_format(1024), audio_format(2048)],
        chunks: Vec::new(),
        clip_start: 0,
        clip_end: 0,
        segments: 1,
        created_unix_secs: 0,
        audio_names: Vec::new(),
        source_file: None,
        audio_file: None,
    }
}

pub fn video_payload(seq: u64, frame: usize) -> Vec<u8> {
    let body_len = 36 + ((seq as usize * 7 + frame * 13) % 50);
    let header = if frame == 0 { 0x65 } else { 0x41 };
    let mut out = Vec::with_capacity(body_len + 4);
    out.extend_from_slice(&(body_len as u32).to_be_bytes());
    out.push(header);
    out.extend((0..body_len - 1).map(|i| (seq as usize * 31 + frame * 17 + i) as u8));
    out
}

pub fn audio_payload(track: usize, frame: usize) -> Vec<u8> {
    let len = 20 + frame % 9;
    (0..len)
        .map(|i| (track * 53 + frame * 3 + i) as u8)
        .collect()
}

#[derive(Clone, Copy)]
pub struct Recipe {
    pub epoch: u32,
    pub first_seq: u64,
    pub chunks: usize,
    pub frames_per_chunk: usize,
    pub audio_tracks: usize,
    pub start_pts: i64,
    pub audio_offsets: [i64; 2],
    pub priming: u32,
    pub width: u32,
}

impl Recipe {
    pub fn new(chunks: usize, audio_tracks: usize) -> Recipe {
        Recipe {
            epoch: 1,
            first_seq: 0,
            chunks,
            frames_per_chunk: 6,
            audio_tracks,
            start_pts: 5 * SECOND,
            audio_offsets: [0, 0],
            priming: 1024,
            width: 1920,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timed {
    pub pts: i64,
    pub duration: u32,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct Recording {
    pub indexes: Vec<ChunkIndex>,
    pub live: Option<ChunkIndex>,
    pub video: Vec<Timed>,
    pub audio: Vec<Vec<Timed>>,
}

struct AudioClock {
    next_pts: i64,
    next_frame: usize,
}

pub fn record(dir: &Path, recipe: Recipe, leave_last_open: bool) -> Recording {
    let formats: Vec<AudioFormat> = (0..recipe.audio_tracks)
        .map(|_| audio_format(recipe.priming))
        .collect();
    let mut clocks: Vec<AudioClock> = (0..recipe.audio_tracks)
        .map(|t| AudioClock {
            next_pts: recipe.start_pts + recipe.audio_offsets[t],
            next_frame: 0,
        })
        .collect();
    let mut recording = Recording {
        audio: vec![Vec::new(); recipe.audio_tracks],
        ..Recording::default()
    };
    for c in 0..recipe.chunks {
        let seq = recipe.first_seq + c as u64;
        let mut writer = ChunkWriter::create(
            dir,
            recipe.epoch,
            seq,
            video_format_wide(recipe.width),
            formats.clone(),
        )
        .unwrap();
        for f in 0..recipe.frames_per_chunk {
            let pts = recipe.start_pts
                + ((c * recipe.frames_per_chunk + f) as i64) * i64::from(FRAME_DURATION);
            let bytes = video_payload(seq, f);
            writer
                .append(TrackId::Video, &bytes, pts, FRAME_DURATION, f == 0)
                .unwrap();
            recording.video.push(Timed {
                pts,
                duration: FRAME_DURATION,
                bytes,
            });
            for (t, clock) in clocks.iter_mut().enumerate() {
                while clock.next_pts < pts + i64::from(FRAME_DURATION) {
                    let bytes = audio_payload(t, clock.next_frame);
                    let track = TrackId::Audio(t as u8);
                    writer
                        .append(track, &bytes, clock.next_pts, AUDIO_FRAME_DURATION, false)
                        .unwrap();
                    recording.audio[t].push(Timed {
                        pts: clock.next_pts,
                        duration: AUDIO_FRAME_DURATION,
                        bytes,
                    });
                    clock.next_pts += i64::from(AUDIO_FRAME_DURATION);
                    clock.next_frame += 1;
                }
            }
        }
        if leave_last_open && c + 1 == recipe.chunks {
            recording.live = writer.snapshot();
        } else {
            recording.indexes.push(writer.seal().unwrap());
        }
    }
    recording
}
