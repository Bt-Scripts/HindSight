use std::fs;
use std::path::{Path, PathBuf};

use super::e2e_tests::{assert_samples, render};
use super::fixtures::{FRAME_DURATION, Recipe, Recording, SECOND, Timed, record};
use super::read::read_clip;
use super::testkit::parse_mp4;
use super::trim::{TrimRange, trim_clip, trimmed_path};
use crate::buffer::layout::load_sealed_metas;
use crate::buffer::select::select;
use crate::buffer::test_support::TempDir;

fn source_clip(dir: &Path) -> (PathBuf, Recording) {
    let recording = record(dir, Recipe::new(4, 2), false);
    let metas = load_sealed_metas(dir).unwrap();
    let selection = select(&metas, None, 3600).unwrap();
    render(dir, &selection);
    (dir.join("clip.mp4"), recording)
}

fn range(start_s: f64, end_s: f64) -> TrimRange {
    TrimRange {
        start_100ns: (start_s * SECOND as f64) as i64,
        end_100ns: (end_s * SECOND as f64) as i64,
    }
}

fn frames(n: f64) -> f64 {
    n * f64::from(FRAME_DURATION) / SECOND as f64
}

#[test]
fn reading_a_written_clip_recovers_every_sample() {
    let dir = TempDir::new();
    let (path, recording) = source_clip(dir.path());
    let clip = read_clip(&path).unwrap();
    assert_eq!(clip.video_samples.len(), recording.video.len());
    assert_eq!(clip.audio_samples.len(), 2);
    assert_eq!(clip.video.width, 1920);
    assert_eq!(clip.audio_names, vec!["Desktop Audio", "Microphone"]);
    let first = clip.video_samples[0].pts;
    let origin = recording.video[0].pts;
    for (sample, timed) in clip.video_samples.iter().zip(&recording.video) {
        assert!((sample.pts - first - (timed.pts - origin)).abs() < 200);
    }
}

#[test]
fn trimming_starts_on_the_keyframe_before_the_start_and_keeps_bytes() {
    let dir = TempDir::new();
    let (path, recording) = source_clip(dir.path());
    let dest = dir.path().join("cut.mp4");
    trim_clip(&path, &dest, range(frames(8.0), frames(15.5))).unwrap();
    let data = fs::read(&dest).unwrap();
    let mp4 = parse_mp4(&data);
    let expected: Vec<&Timed> = recording.video[6..16].iter().collect();
    assert_samples(&data, &mp4.tracks[0], &expected);
    assert_eq!(mp4.tracks.len(), 3);
    assert!(mp4.tracks[1..].iter().all(|t| !t.sizes.is_empty()));
    let reread = read_clip(&dest).unwrap();
    assert_eq!(reread.video_samples.len(), 10);
    assert!(reread.video_samples[0].keyframe);
}

#[test]
fn trimmed_audio_stays_a_contiguous_slice_of_the_source() {
    let dir = TempDir::new();
    let (path, recording) = source_clip(dir.path());
    let dest = dir.path().join("cut.mp4");
    trim_clip(&path, &dest, range(frames(7.0), frames(18.0))).unwrap();
    let data = fs::read(&dest).unwrap();
    let mp4 = parse_mp4(&data);
    let ranges = mp4.tracks[1].sample_ranges();
    let (offset, size) = ranges[0];
    let first_bytes = &data[offset as usize..offset as usize + size as usize];
    let start = recording.audio[0].iter().position(|t| t.bytes == first_bytes).unwrap();
    let expected: Vec<&Timed> = recording.audio[0][start..start + ranges.len()].iter().collect();
    assert_samples(&data, &mp4.tracks[1], &expected);
}

#[test]
fn trimming_can_replace_the_source_file() {
    let dir = TempDir::new();
    let (path, recording) = source_clip(dir.path());
    let before = fs::metadata(&path).unwrap().len();
    trim_clip(&path, &path, range(0.0, frames(6.0))).unwrap();
    let after = read_clip(&path).unwrap();
    assert!(fs::metadata(&path).unwrap().len() < before);
    assert_eq!(after.video_samples.len(), 6);
    assert!(after.video_samples.len() < recording.video.len());
    assert!(!dir.path().join("clip.mp4.partial").exists());
}

#[test]
fn empty_or_reversed_ranges_are_rejected() {
    let dir = TempDir::new();
    let (path, _) = source_clip(dir.path());
    let dest = dir.path().join("cut.mp4");
    assert!(trim_clip(&path, &dest, range(3.0, 3.0)).is_err());
    assert!(trim_clip(&path, &dest, range(3.0, 1.0)).is_err());
    assert!(!dest.exists());
}

#[test]
fn trimmed_path_picks_an_unused_name() {
    let dir = TempDir::new();
    let source = dir.path().join("Game 2026.mp4");
    assert_eq!(trimmed_path(&source), dir.path().join("Game 2026 trimmed.mp4"));
    fs::write(dir.path().join("Game 2026 trimmed.mp4"), b"x").unwrap();
    assert_eq!(trimmed_path(&source), dir.path().join("Game 2026 trimmed 2.mp4"));
}

#[test]
fn an_oversized_top_level_box_is_rejected_without_overflow() {
    let dir = TempDir::new();
    let path = dir.path().join("bad.mp4");
    let mut data = vec![0, 0, 0, 1];
    data.extend_from_slice(b"free");
    data.extend_from_slice(&(u64::MAX - 4).to_be_bytes());
    data.extend_from_slice(&[0; 16]);
    fs::write(&path, data).unwrap();
    assert!(read_clip(&path).is_err());
}

#[test]
fn a_huge_fixed_sample_count_is_rejected() {
    let dir = TempDir::new();
    let (path, _) = source_clip(dir.path());
    let mut data = fs::read(&path).unwrap();
    let at = data.windows(4).position(|w| w == b"stsz").unwrap() + 8;
    data[at..at + 4].copy_from_slice(&1u32.to_be_bytes());
    data[at + 4..at + 8].copy_from_slice(&u32::MAX.to_be_bytes());
    fs::write(&path, data).unwrap();
    assert!(read_clip(&path).is_err());
}
