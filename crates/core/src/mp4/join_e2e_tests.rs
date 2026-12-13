use super::e2e_tests::{Output, assert_samples, render};
use super::fixtures::{FRAME_DURATION, Recipe, Recording, SECOND, Timed, record};
use super::testkit::ParsedTrack;
use super::timing::to_ticks;
use crate::buffer::index::ChunkMeta;
use crate::buffer::layout::load_sealed_metas;
use crate::buffer::select::select;
use crate::buffer::test_support::TempDir;

const VIDEO_SCALE: u32 = 90_000;
const AUDIO_SCALE: u32 = 48_000;
const AAC_FRAME_TICKS: f64 = 1024.0;
const GAP: i64 = 120 * SECOND;

fn epoch_recipe(epoch: u32, first_seq: u64, chunks: usize, start_pts: i64) -> Recipe {
    Recipe {
        epoch,
        first_seq,
        start_pts,
        ..Recipe::new(chunks, 1)
    }
}

fn content(recording: &Recording) -> i64 {
    recording.video.iter().map(|v| i64::from(v.duration)).sum()
}

fn video_end(recording: &Recording) -> i64 {
    recording
        .video
        .last()
        .map_or(0, |v| v.pts + i64::from(v.duration))
}

fn video_start(recording: &Recording) -> i64 {
    recording.video.first().map_or(0, |v| v.pts)
}

fn first_epoch_audio(recording: &Recording) -> Vec<&Timed> {
    let (start, end) = (video_start(recording), video_end(recording));
    recording.audio[0]
        .iter()
        .filter(|s| s.pts + i64::from(s.duration) > start && s.pts < end)
        .collect()
}

fn later_epoch_audio(recording: &Recording) -> Vec<&Timed> {
    let (start, end) = (video_start(recording), video_end(recording));
    recording.audio[0]
        .iter()
        .filter(|s| s.pts >= start && s.pts < end)
        .collect()
}

fn presentation_seconds(track: &ParsedTrack, sample: usize) -> f64 {
    let decode: u64 = track.deltas()[..sample].iter().map(|&d| u64::from(d)).sum();
    let (empty_ms, media_time) = match track.elst.as_slice() {
        [(empty, -1), (_, media)] => (f64::from(*empty), f64::from(*media)),
        [(_, media)] => (0.0, f64::from(*media)),
        other => panic!("unexpected edit list {other:?}"),
    };
    (decode as f64 - media_time) / f64::from(track.timescale) + empty_ms / 1000.0
}

fn render_all(dir: &std::path::Path) -> Output {
    let sealed: Vec<ChunkMeta> = load_sealed_metas(dir).unwrap();
    let selection = select(&sealed, None, 3600).unwrap();
    assert!(selection.truncated);
    render(dir, &selection)
}

struct TwoEpochs {
    _dir: TempDir,
    first: Recording,
    second: Recording,
    out: Output,
}

fn two_epochs() -> TwoEpochs {
    let dir = TempDir::new();
    let first = record(dir.path(), epoch_recipe(1, 0, 3, 5 * SECOND), false);
    let mut later = epoch_recipe(2, 3, 2, video_end(&first) + GAP);
    later.audio_offsets = [-50_000, 0];
    let second = record(dir.path(), later, false);
    let out = render_all(dir.path());
    TwoEpochs {
        _dir: dir,
        first,
        second,
        out,
    }
}

#[test]
fn decode_timestamps_stay_monotonic_and_frame_paced_across_the_join() {
    let joined = two_epochs();
    let video = &joined.out.mp4.tracks[0];
    let frame_ticks = to_ticks(i64::from(FRAME_DURATION), VIDEO_SCALE) as u32;
    let deltas = video.deltas();
    assert_eq!(
        deltas.len(),
        joined.first.video.len() + joined.second.video.len()
    );
    assert!(deltas.iter().all(|&d| d > 0));
    assert!(
        deltas.iter().all(|&d| d.abs_diff(frame_ticks) <= 1),
        "a delta strays from the frame duration: {deltas:?}"
    );
    let boundary = joined.first.video.len();
    assert_eq!(video.stss, Some(vec![1, 7, 13, 19, 25]));
    assert!(
        video
            .stss
            .as_ref()
            .unwrap()
            .contains(&(boundary as u32 + 1))
    );
}

#[test]
fn joined_duration_equals_the_sum_of_the_recorded_parts() {
    let joined = two_epochs();
    let total = content(&joined.first) + content(&joined.second);
    assert_eq!(joined.out.stats.duration_100ns, total);
    let video = &joined.out.mp4.tracks[0];
    let expected_ticks = to_ticks(total, VIDEO_SCALE) as u64;
    assert!(video.media_duration().abs_diff(expected_ticks) <= 1);
    let expected_ms = to_ticks(total, 1000) as u32;
    assert!(joined.out.mp4.mvhd_duration.abs_diff(expected_ms) <= 1);
    assert!(joined.out.mp4.mvhd_duration < 11_000);
}

#[test]
fn chunk_offsets_point_at_the_right_bytes_in_both_epochs() {
    let joined = two_epochs();
    let mp4 = &joined.out.mp4;
    let video: Vec<&Timed> = joined
        .first
        .video
        .iter()
        .chain(&joined.second.video)
        .collect();
    assert_samples(&joined.out.data, &mp4.tracks[0], &video);
    let mut audio = first_epoch_audio(&joined.first);
    audio.extend(later_epoch_audio(&joined.second));
    assert_samples(&joined.out.data, &mp4.tracks[1], &audio);
    assert_eq!(mp4.tracks[0].offsets.len(), 5);
    assert_eq!(mp4.tracks[1].offsets.len(), 5);
    assert_eq!(mp4.mdat.end, joined.out.data.len());
}

#[test]
fn audio_lines_up_with_video_at_the_boundary() {
    let joined = two_epochs();
    let (video, audio) = (&joined.out.mp4.tracks[0], &joined.out.mp4.tracks[1]);
    let video_join = presentation_seconds(video, joined.first.video.len());
    let first_audio = first_epoch_audio(&joined.first).len();
    let audio_join = presentation_seconds(audio, first_audio);
    let frame = AAC_FRAME_TICKS / f64::from(AUDIO_SCALE);
    let drift = audio_join - video_join;
    assert!(
        drift.abs() < frame,
        "audio {audio_join:.4}s vs video {video_join:.4}s"
    );
    let skipped = joined.second.audio[0][0].pts < video_start(&joined.second);
    assert!(skipped, "the fixture should start audio before the IDR");
}

#[test]
fn a_live_snapshot_from_the_new_epoch_joins_sealed_older_epochs() {
    let dir = TempDir::new();
    let first = record(dir.path(), epoch_recipe(1, 0, 2, 5 * SECOND), false);
    let later = epoch_recipe(2, 2, 2, video_end(&first) + GAP);
    let second = record(dir.path(), later, true);
    let sealed = load_sealed_metas(dir.path()).unwrap();
    let selection = select(&sealed, second.live.as_ref(), 3600).unwrap();
    assert_eq!(selection.epochs(), vec![1, 2]);
    let out = render(dir.path(), &selection);
    let total = content(&first) + content(&second);
    assert_eq!(out.stats.duration_100ns, total);
    let video: Vec<&Timed> = first.video.iter().chain(&second.video).collect();
    assert_samples(&out.data, &out.mp4.tracks[0], &video);
}

#[test]
fn three_epochs_collapse_every_gap() {
    let dir = TempDir::new();
    let a = record(dir.path(), epoch_recipe(1, 0, 1, 5 * SECOND), false);
    let b = record(
        dir.path(),
        epoch_recipe(2, 1, 1, video_end(&a) + GAP),
        false,
    );
    let c = record(
        dir.path(),
        epoch_recipe(3, 2, 1, video_end(&b) + 3 * GAP),
        false,
    );
    let out = render_all(dir.path());
    let total = content(&a) + content(&b) + content(&c);
    assert_eq!(out.stats.duration_100ns, total);
    let video = &out.mp4.tracks[0];
    let frame_ticks = to_ticks(i64::from(FRAME_DURATION), VIDEO_SCALE) as u32;
    assert!(video.deltas().iter().all(|&d| d.abs_diff(frame_ticks) <= 1));
}
