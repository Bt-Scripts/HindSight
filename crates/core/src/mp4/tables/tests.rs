use super::*;
use crate::buffer::index::{AudioFormat, ChunkKey, VideoFormat};
use crate::mp4::plan::PlannedChunk;
use std::path::Path;

const MS: i64 = 10_000;

fn video(pts_ms: i64, size: u32, offset: u64, keyframe: bool) -> SampleEntry {
    SampleEntry {
        track: TrackId::Video,
        offset,
        size,
        pts: pts_ms * MS,
        duration: 100 * MS as u32,
        keyframe,
    }
}

fn audio(pts_ms: i64, size: u32, offset: u64) -> SampleEntry {
    SampleEntry {
        track: TrackId::Audio(0),
        offset,
        size,
        pts: pts_ms * MS,
        duration: 20 * MS as u32,
        keyframe: false,
    }
}

fn plan_with(chunks: Vec<PlannedChunk>, priming: u32) -> ClipPlan {
    ClipPlan {
        dir: Path::new("d").to_path_buf(),
        video: VideoFormat {
            width: 16,
            height: 16,
            sps: vec![],
            pps: vec![],
        },
        audio: vec![AudioFormat {
            sample_rate: 48_000,
            channels: 2,
            audio_specific_config: vec![],
            priming_samples: priming,
        }],
        clip_start: chunks[0].video[0].pts,
        clip_end: 200 * MS,
        segments: 1,
        chunks,
        created_unix_secs: 0,
        audio_names: Vec::new(),
        source_file: None,
        audio_file: None,
    }
}

fn chunk(seq: u64, v: Vec<SampleEntry>, a: Vec<SampleEntry>) -> PlannedChunk {
    PlannedChunk {
        key: ChunkKey { epoch: 0, seq },
        video: v,
        audio: vec![a],
    }
}

#[test]
fn interleaves_runs_per_chunk_and_accumulates_offsets() {
    let first = chunk(
        0,
        vec![video(0, 100, 0, true)],
        vec![audio(0, 7, 0), audio(20, 7, 7)],
    );
    let second = chunk(1, vec![video(100, 50, 0, true)], vec![audio(100, 9, 0)]);
    let layout = build_layout(&plan_with(vec![first, second], 0)).unwrap();
    let video_runs: Vec<(u32, u64)> = layout.tracks[0]
        .runs
        .iter()
        .map(|r| (r.samples, r.offset))
        .collect();
    let audio_runs: Vec<(u32, u64)> = layout.tracks[1]
        .runs
        .iter()
        .map(|r| (r.samples, r.offset))
        .collect();
    assert_eq!(video_runs, vec![(1, 0), (1, 114)]);
    assert_eq!(audio_runs, vec![(2, 100), (1, 164)]);
    assert_eq!(layout.payload_len, 100 + 14 + 50 + 9);
    let lens: Vec<u64> = layout.copies.iter().map(|c| c.len).collect();
    assert_eq!(lens, vec![100, 14, 50, 9]);
    assert_eq!(layout.copies[3].offset, 0);
    assert!(layout.copies[1].path.to_string_lossy().ends_with(".a1"));
}

#[test]
fn sync_table_lists_keyframes_one_based() {
    let v = vec![
        video(0, 1, 0, true),
        video(100, 1, 1, false),
        video(200, 1, 2, true),
    ];
    let layout = build_layout(&plan_with(vec![chunk(0, v, vec![])], 0)).unwrap();
    assert_eq!(layout.tracks.len(), 1);
    assert_eq!(layout.tracks[0].sync, vec![1, 3]);
    assert_eq!(layout.tracks[0].sizes, vec![1, 1, 1]);
    assert_eq!(layout.tracks[0].deltas, vec![9000, 9000, 9000]);
    assert_eq!(layout.tracks[0].media_duration, 27_000);
    assert_eq!(
        layout.tracks[0].edits,
        vec![Edit {
            segment_duration: 300,
            media_time: 0
        }]
    );
}

#[test]
fn audio_aligned_with_video_skips_only_priming() {
    let c = chunk(
        0,
        vec![video(0, 1, 0, true)],
        vec![audio(0, 1, 0), audio(20, 1, 1)],
    );
    let layout = build_layout(&plan_with(vec![c], 1024)).unwrap();
    let track = &layout.tracks[1];
    assert_eq!(track.timescale, 48_000);
    assert_eq!(track.deltas, vec![960, 960]);
    assert_eq!(
        track.edits,
        vec![Edit {
            segment_duration: 19,
            media_time: 1024
        }]
    );
    assert_eq!(track.track_id, 2);
}

#[test]
fn late_audio_gets_an_empty_edit() {
    let c = chunk(
        0,
        vec![video(0, 1, 0, true)],
        vec![audio(50, 1, 0), audio(70, 1, 1)],
    );
    let layout = build_layout(&plan_with(vec![c], 0)).unwrap();
    assert_eq!(
        layout.tracks[1].edits,
        vec![
            Edit {
                segment_duration: 50,
                media_time: EMPTY_EDIT
            },
            Edit {
                segment_duration: 40,
                media_time: 0
            },
        ]
    );
}

#[test]
fn early_audio_is_trimmed_by_advancing_media_time() {
    let c = chunk(
        0,
        vec![video(0, 1, 0, true)],
        vec![audio(-10, 1, 0), audio(10, 1, 1)],
    );
    let layout = build_layout(&plan_with(vec![c], 1024)).unwrap();
    assert_eq!(
        layout.tracks[1].edits,
        vec![Edit {
            segment_duration: 9,
            media_time: 1024 + 480
        }]
    );
}

#[test]
fn audio_consumed_entirely_by_priming_drops_the_track() {
    let c = chunk(0, vec![video(0, 1, 0, true)], vec![audio(0, 5, 0)]);
    let layout = build_layout(&plan_with(vec![c], 4096)).unwrap();
    assert_eq!(layout.tracks.len(), 1);
    assert_eq!(layout.copies.len(), 1);
    assert_eq!(layout.payload_len, 1);
}

#[test]
fn missing_audio_samples_drop_the_track_and_renumber() {
    let c = chunk(0, vec![video(0, 1, 0, true)], vec![]);
    let layout = build_layout(&plan_with(vec![c], 0)).unwrap();
    assert_eq!(layout.tracks.len(), 1);
    assert_eq!(layout.tracks[0].presentation_duration(), 100);
}

#[test]
fn audio_tracks_are_cut_to_the_shortest_so_players_pick_the_first() {
    let edit = |segment_duration| Edit { segment_duration, media_time: 0 };
    let track = |kind, edits: Vec<Edit>| TrackPlan {
        kind,
        track_id: 1,
        timescale: 48_000,
        sizes: vec![],
        deltas: vec![],
        sync: vec![],
        runs: vec![],
        media_duration: 0,
        edits,
    };
    let mut tracks = vec![
        track(TrackKind::Video, vec![edit(16_000)]),
        track(TrackKind::Audio(0), vec![Edit { segment_duration: 5, media_time: EMPTY_EDIT }, edit(15_967)]),
        track(TrackKind::Audio(1), vec![edit(15_946)]),
    ];
    equalize_audio_lengths(&mut tracks);
    assert_eq!(tracks[0].presentation_duration(), 16_000);
    assert_eq!(tracks[1].presentation_duration(), 15_946);
    assert_eq!(tracks[1].edits[0].segment_duration, 5);
    assert_eq!(tracks[2].presentation_duration(), 15_946);
}
