use std::fs;
use std::path::{Path, PathBuf};

use crate::buffer::chunk_writer::ChunkWriter;
use crate::buffer::index::{AudioFormat, ChunkIndex, ChunkMeta, TrackId, VideoFormat};
use crate::buffer::select::select;
use crate::mp4::{ClipPlan, write_clip};

pub const FRAME_DURATION: u32 = 333_333;
pub const AUDIO_FRAME_DURATION: u32 = 213_333;
pub const FRAMES_PER_CHUNK: usize = 6;
pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;
const START_PTS: i64 = 50_000_000;
const SPS: [u8; 26] = [
    0x67, 0x64, 0x00, 0x28, 0xAC, 0xD9, 0x40, 0x78, 0x02, 0x27, 0xE5, 0xC0, 0x44, 0x00, 0x00, 0x03,
    0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0xF0, 0x3C, 0x60, 0xC6,
];
const PPS: [u8; 4] = [0x68, 0xEE, 0x3C, 0x80];

fn video_format() -> VideoFormat {
    VideoFormat {
        width: WIDTH,
        height: HEIGHT,
        sps: SPS.to_vec(),
        pps: PPS.to_vec(),
    }
}

fn audio_format() -> AudioFormat {
    AudioFormat {
        sample_rate: 48_000,
        channels: 2,
        audio_specific_config: vec![0x11, 0x90],
        priming_samples: 1024,
    }
}

fn video_payload(frame: usize) -> Vec<u8> {
    let body_len = 40 + frame % 7;
    let mut out = (body_len as u32).to_be_bytes().to_vec();
    out.push(if frame.is_multiple_of(FRAMES_PER_CHUNK) {
        0x65
    } else {
        0x41
    });
    out.extend((1..body_len).map(|i| (frame + i) as u8));
    out
}

fn record_chunk(dir: &Path, seq: u64, audio_tracks: usize, audio_pts: &mut [i64]) -> ChunkIndex {
    let formats = vec![audio_format(); audio_tracks];
    let mut writer = ChunkWriter::create(dir, 1, seq, video_format(), formats).unwrap();
    for f in 0..FRAMES_PER_CHUNK {
        let frame = seq as usize * FRAMES_PER_CHUNK + f;
        let pts = START_PTS + frame as i64 * i64::from(FRAME_DURATION);
        writer
            .append(
                TrackId::Video,
                &video_payload(frame),
                pts,
                FRAME_DURATION,
                f == 0,
            )
            .unwrap();
        for (track, next) in audio_pts.iter_mut().enumerate() {
            while *next < pts + i64::from(FRAME_DURATION) {
                let data = vec![track as u8 + 1; 24];
                writer
                    .append(
                        TrackId::Audio(track as u8),
                        &data,
                        *next,
                        AUDIO_FRAME_DURATION,
                        false,
                    )
                    .unwrap();
                *next += i64::from(AUDIO_FRAME_DURATION);
            }
        }
    }
    writer.seal().unwrap()
}

pub fn write_synthetic_clip(dir: &Path, name: &str, audio_tracks: usize, chunks: usize) -> PathBuf {
    let chunk_dir = dir.join(format!("{name}.chunks"));
    fs::create_dir_all(&chunk_dir).unwrap();
    let mut audio_pts = vec![START_PTS; audio_tracks];
    let metas: Vec<ChunkMeta> = (0..chunks as u64)
        .map(|seq| record_chunk(&chunk_dir, seq, audio_tracks, &mut audio_pts).meta())
        .collect();
    let end = metas.last().map_or(0, |m| m.end_pts);
    let selection = select(&metas, None, end, 3_600).unwrap();
    let plan = ClipPlan::build(&selection, &chunk_dir).unwrap();
    let dest = dir.join(name);
    write_clip(&plan, &dest).unwrap();
    fs::remove_dir_all(&chunk_dir).unwrap();
    dest
}

pub fn expected_duration_ms(chunks: usize) -> u64 {
    let ticks = (chunks * FRAMES_PER_CHUNK) as u64 * u64::from(FRAME_DURATION);
    (ticks + 5_000) / 10_000
}
