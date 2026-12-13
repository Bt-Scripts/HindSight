use std::fs;
use std::path::Path;

use super::fixtures::{Recipe, Recording, SECOND, Timed, record};
use super::h264::avcc_record;
use super::plan::ClipPlan;
use super::sample_entry::esds_box;
use super::testkit::{ParsedMp4, ParsedTrack, parse_mp4};
use super::timing::to_ticks;
use super::writer::{ClipStats, partial_path, write_clip};
use super::{Mp4Error, fixtures};
use crate::buffer::index::ChunkMeta;
use crate::buffer::layout::{load_sealed_metas, scan_sealed};
use crate::buffer::select::{Selection, select};
use crate::buffer::test_support::TempDir;

struct Output {
    data: Vec<u8>,
    mp4: ParsedMp4,
    stats: ClipStats,
}

fn metas(recording: &Recording) -> Vec<ChunkMeta> {
    recording.indexes.iter().map(|i| i.meta()).collect()
}

fn select_all(recording: &Recording) -> Selection {
    let end = recording
        .video
        .last()
        .map_or(0, |v| v.pts + i64::from(v.duration));
    select(&metas(recording), recording.live.as_ref(), end, 3600).unwrap()
}

fn render(dir: &Path, selection: &Selection) -> Output {
    let plan = ClipPlan::build(selection, dir)
        .unwrap()
        .with_created_unix_secs(1_700_000_000);
    let dest = dir.join("clip.mp4");
    let stats = write_clip(&plan, &dest).unwrap();
    let data = fs::read(&dest).unwrap();
    let mp4 = parse_mp4(&data);
    Output { data, mp4, stats }
}

fn assert_samples(data: &[u8], track: &ParsedTrack, expected: &[&Timed]) {
    let ranges = track.sample_ranges();
    assert_eq!(ranges.len(), expected.len());
    for ((offset, size), sample) in ranges.iter().zip(expected) {
        let at = *offset as usize;
        assert_eq!(&data[at..at + *size as usize], sample.bytes.as_slice());
    }
}

fn kept_audio(recording: &Recording, track: usize) -> Vec<&Timed> {
    let start = recording.video[0].pts;
    let last = recording.video.last().unwrap();
    let end = last.pts + i64::from(last.duration);
    recording.audio[track]
        .iter()
        .filter(|s| s.pts + i64::from(s.duration) > start && s.pts < end)
        .collect()
}

fn all_video(recording: &Recording) -> Vec<&Timed> {
    recording.video.iter().collect()
}

#[test]
fn video_only_clip_has_a_complete_faststart_structure() {
    let dir = TempDir::new();
    let recording = record(dir.path(), Recipe::new(3, 0), false);
    let out = render(dir.path(), &select_all(&recording));
    let mp4 = &out.mp4;
    assert_eq!(mp4.top_level, vec![*b"ftyp", *b"moov", *b"mdat"]);
    assert_eq!(mp4.brands, vec![*b"isom", *b"iso2", *b"avc1", *b"mp41"]);
    assert_eq!(mp4.mdat.end, out.data.len());
    assert_eq!(mp4.tracks.len(), 1);
    assert_eq!(mp4.next_track_id, 2);
    let video = &mp4.tracks[0];
    assert_eq!(&video.handler, b"vide");
    assert_eq!(video.name, "Hindsight Video");
    assert_eq!((video.width, video.height), (1920, 1080));
    assert_eq!((video.volume, video.language), (0, 0x55C4));
    assert_eq!(video.timescale, 90_000);
    assert_eq!(&video.entry_kind, b"avc1");
    assert_eq!(
        video.avcc,
        avcc_record(&fixtures::HIGH_SPS, &fixtures::PPS).unwrap()
    );
    assert_eq!(video.sizes.len(), 18);
    assert_eq!(video.stss, Some(vec![1, 7, 13]));
    assert_eq!(video.media_duration(), 54_000);
    assert_eq!(u64::from(video.mdhd_duration), video.media_duration());
    assert_eq!(video.elst, vec![(600, 0)]);
    assert_eq!(video.tkhd_duration, 600);
    assert_eq!((mp4.mvhd_timescale, mp4.mvhd_duration), (1000, 600));
    assert_eq!(video.stsc, vec![(1, 6)]);
    assert_eq!(video.offsets.len(), 3);
    assert_eq!(video.offsets[0] as usize, mp4.mdat.start);
    assert_samples(&out.data, video, &all_video(&recording));
}

#[test]
fn two_audio_tracks_are_interleaved_per_chunk_and_byte_exact() {
    let dir = TempDir::new();
    let recording = record(dir.path(), Recipe::new(3, 2), false);
    let out = render(dir.path(), &select_all(&recording));
    let mp4 = &out.mp4;
    assert_eq!(mp4.tracks.len(), 3);
    assert_eq!(mp4.next_track_id, 4);
    let names: Vec<&str> = mp4.tracks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["Hindsight Video", "Desktop Audio", "Microphone"]
    );
    let ids: Vec<u32> = mp4.tracks.iter().map(|t| t.track_id).collect();
    assert_eq!(ids, vec![1, 2, 3]);
    assert_samples(&out.data, &mp4.tracks[0], &all_video(&recording));
    for (slot, track) in mp4.tracks[1..].iter().enumerate() {
        let expected = kept_audio(&recording, slot);
        assert_eq!(&track.handler, b"soun");
        assert_eq!((track.volume, track.width, track.height), (0x0100, 0, 0));
        assert_eq!(track.timescale, 48_000);
        assert_eq!(&track.entry_kind, b"mp4a");
        assert_eq!(track.sizes.len(), 29);
        assert_eq!(track.media_duration(), 29 * 1024);
        assert!(track.deltas().iter().all(|&d| d == 1024));
        assert_eq!(track.elst, vec![(597, 1024)]);
        assert_eq!(track.tkhd_duration, 597);
        let expected_esds = esds_box(track.track_id, &[0x11, 0x90], 0);
        assert_eq!(track.esds, expected_esds[8..].to_vec());
        assert_samples(&out.data, track, &expected);
    }
    for c in 0..3 {
        let starts: Vec<u64> = mp4.tracks.iter().map(|t| t.offsets[c]).collect();
        assert!(
            starts.windows(2).all(|w| w[0] < w[1]),
            "chunk {c}: {starts:?}"
        );
        if c > 0 {
            assert!(mp4.tracks[2].offsets[c - 1] < mp4.tracks[0].offsets[c]);
        }
    }
    assert_eq!(out.stats.tracks, 3);
    assert_eq!(out.stats.video_samples, 18);
    assert_eq!(out.stats.audio_samples, 58);
    assert_eq!(out.stats.chunks, 3);
    assert_eq!(out.stats.file_bytes, out.data.len() as u64);
    assert_eq!(out.stats.wide_tracks, 0);
}

#[test]
fn durations_are_consistent_across_boxes() {
    let dir = TempDir::new();
    let mut recipe = Recipe::new(4, 2);
    recipe.audio_offsets = [3_000_000, -500_000];
    let recording = record(dir.path(), recipe, false);
    let out = render(dir.path(), &select_all(&recording));
    let mut longest = 0;
    for track in &out.mp4.tracks {
        let edit_total: u64 = track.elst.iter().map(|&(d, _)| u64::from(d)).sum();
        assert_eq!(u64::from(track.tkhd_duration), edit_total);
        assert_eq!(u64::from(track.mdhd_duration), track.media_duration());
        assert_eq!(track.deltas().len(), track.sizes.len());
        longest = longest.max(track.tkhd_duration);
    }
    assert_eq!(out.mp4.mvhd_duration, longest);
}

#[test]
fn audio_that_starts_before_the_video_is_trimmed_by_the_edit_list() {
    let dir = TempDir::new();
    let mut recipe = Recipe::new(3, 1);
    recipe.audio_offsets = [-1_000_000, 0];
    let recording = record(dir.path(), recipe, false);
    let out = render(dir.path(), &select_all(&recording));
    let track = &out.mp4.tracks[1];
    let expected = kept_audio(&recording, 0);
    assert_eq!(expected.len(), recording.audio[0].len() - 4);
    assert_samples(&out.data, track, &expected);
    let skipped = to_ticks(recording.video[0].pts - expected[0].pts, 48_000);
    assert_eq!(skipped, 704);
    assert_eq!(track.elst.len(), 1);
    assert_eq!(track.elst[0].1, 1024 + 704);
}

#[test]
fn audio_that_starts_after_the_video_gets_an_empty_edit() {
    let dir = TempDir::new();
    let mut recipe = Recipe::new(3, 1);
    recipe.audio_offsets = [2_000_000, 0];
    let recording = record(dir.path(), recipe, false);
    let out = render(dir.path(), &select_all(&recording));
    let track = &out.mp4.tracks[1];
    assert_eq!(track.elst.len(), 2);
    assert_eq!(track.elst[0], (200, -1));
    assert_eq!(track.elst[1].1, 1024);
    assert_samples(&out.data, track, &kept_audio(&recording, 0));
}

#[test]
fn live_chunk_snapshot_is_included_in_the_clip() {
    let dir = TempDir::new();
    let recording = record(dir.path(), Recipe::new(3, 1), true);
    assert_eq!(recording.indexes.len(), 2);
    let selection = select_all(&recording);
    assert!(selection.live.is_some());
    let out = render(dir.path(), &selection);
    let video = &out.mp4.tracks[0];
    assert_eq!(video.sizes.len(), 18);
    assert_eq!(video.offsets.len(), 3);
    assert_samples(&out.data, video, &all_video(&recording));
    let audio = &out.mp4.tracks[1];
    let live_audio_end = selection
        .live
        .as_ref()
        .unwrap()
        .samples
        .iter()
        .filter(|s| s.track != crate::buffer::index::TrackId::Video)
        .count();
    assert!(live_audio_end > 0);
    assert_eq!(audio.offsets.len(), 3);
}

#[test]
fn requested_length_selects_a_keyframe_start_and_covers_the_request() {
    let dir = TempDir::new();
    let mut recipe = Recipe::new(10, 1);
    recipe.frames_per_chunk = 60;
    let recording = record(dir.path(), recipe, false);
    let sealed = load_sealed_metas(dir.path()).unwrap();
    assert_eq!(sealed.len(), 10);
    let now = recording
        .video
        .last()
        .map(|v| v.pts + i64::from(v.duration))
        .unwrap();
    let selection = select(&sealed, None, now, 7).unwrap();
    assert!(!selection.truncated);
    assert!(selection.covered_100ns() >= 7 * SECOND);
    let out = render(dir.path(), &selection);
    let video = &out.mp4.tracks[0];
    assert_eq!(video.stss.as_ref().and_then(|s| s.first()), Some(&1));
    let first_chunk = selection.sealed[0].seq as usize;
    assert_eq!(video.sizes.len(), (10 - first_chunk) * 60);
    let expected: Vec<&Timed> = recording.video[first_chunk * 60..].iter().collect();
    assert_samples(&out.data, video, &expected);
}

#[test]
fn only_the_newest_epoch_ends_up_in_the_clip() {
    let dir = TempDir::new();
    let old = record(dir.path(), Recipe::new(3, 1), false);
    assert_eq!(old.indexes.len(), 3);
    let mut recipe = Recipe::new(2, 1);
    recipe.epoch = 2;
    recipe.start_pts = 100 * SECOND;
    let new = record(dir.path(), recipe, false);
    assert_eq!(scan_sealed(dir.path()).unwrap().len(), 5);
    let sealed = load_sealed_metas(dir.path()).unwrap();
    let now = new
        .video
        .last()
        .map(|v| v.pts + i64::from(v.duration))
        .unwrap();
    let selection = select(&sealed, None, now, 600).unwrap();
    assert_eq!(selection.epoch, 2);
    assert!(selection.truncated);
    let out = render(dir.path(), &selection);
    assert_samples(&out.data, &out.mp4.tracks[0], &all_video(&new));
}

#[test]
fn a_finished_clip_has_no_partial_file_and_replaces_existing_output() {
    let dir = TempDir::new();
    let recording = record(dir.path(), Recipe::new(2, 0), false);
    let selection = select_all(&recording);
    let plan = ClipPlan::build(&selection, dir.path()).unwrap();
    let dest = dir.path().join("out.mp4");
    fs::write(&dest, b"old").unwrap();
    write_clip(&plan, &dest).unwrap();
    assert!(!partial_path(&dest).exists());
    assert!(fs::read(&dest).unwrap().len() > 100);
}

#[test]
fn a_failed_write_leaves_neither_partial_nor_destination() {
    let dir = TempDir::new();
    let recording = record(dir.path(), Recipe::new(2, 1), false);
    let selection = select_all(&recording);
    let plan = ClipPlan::build(&selection, dir.path()).unwrap();
    let victim = crate::buffer::layout::chunk_path(
        dir.path(),
        selection.sealed[1],
        crate::buffer::layout::ChunkFile::Audio(0),
    );
    fs::remove_file(victim).unwrap();
    let dest = dir.path().join("broken.mp4");
    let error = write_clip(&plan, &dest).unwrap_err();
    assert!(matches!(error, Mp4Error::Io { .. }));
    assert!(!dest.exists());
    assert!(!partial_path(&dest).exists());
}

#[test]
fn a_truncated_source_file_is_reported() {
    let dir = TempDir::new();
    let recording = record(dir.path(), Recipe::new(2, 0), false);
    let selection = select_all(&recording);
    let plan = ClipPlan::build(&selection, dir.path()).unwrap();
    let path = crate::buffer::layout::chunk_path(
        dir.path(),
        selection.sealed[0],
        crate::buffer::layout::ChunkFile::Video,
    );
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    let dest = dir.path().join("short.mp4");
    let error = write_clip(&plan, &dest).unwrap_err();
    assert!(matches!(error, Mp4Error::ShortSource { .. }));
    assert!(!dest.exists());
}

#[test]
fn missing_index_files_fail_planning_with_a_buffer_error() {
    let dir = TempDir::new();
    let recording = record(dir.path(), Recipe::new(2, 0), false);
    let selection = select_all(&recording);
    fs::remove_file(crate::buffer::layout::chunk_path(
        dir.path(),
        selection.sealed[0],
        crate::buffer::layout::ChunkFile::Index,
    ))
    .unwrap();
    assert!(matches!(
        ClipPlan::build(&selection, dir.path()),
        Err(Mp4Error::Buffer(_))
    ));
}
