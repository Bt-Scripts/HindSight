use super::router::{Action, AudioQueue, AudioSample, OpenChunk, Router, VideoSample};
use crate::buffer::index::VideoFormat;

const FRAME: i64 = 166_666;

fn format(tag: u8) -> VideoFormat {
    VideoFormat {
        width: 64,
        height: 64,
        sps: vec![0x67, tag],
        pps: vec![0x68, tag],
    }
}

fn video(epoch: u32, pts: i64, keyframe: bool, with_format: bool) -> VideoSample {
    VideoSample {
        epoch,
        pts,
        duration: FRAME as u32,
        keyframe,
        data: vec![1],
        format: with_format.then(|| format(epoch as u8)),
    }
}

fn idr(epoch: u32, pts: i64) -> VideoSample {
    video(epoch, pts, true, true)
}

fn delta(epoch: u32, pts: i64) -> VideoSample {
    video(epoch, pts, false, false)
}

fn audio(track: u8, pts: i64) -> AudioSample {
    AudioSample {
        track,
        pts,
        duration: 213_333,
        data: vec![2],
    }
}

fn describe(actions: &[Action]) -> Vec<String> {
    actions
        .iter()
        .map(|action| match action {
            Action::Seal => "seal".to_string(),
            Action::Open { epoch, seq, .. } => format!("open e{epoch} s{seq}"),
            Action::Video(v) => format!("v{}", v.pts),
            Action::Audio(a) => format!("a{}@{}", a.track, a.pts),
        })
        .collect()
}

#[test]
fn first_chunk_opens_at_the_first_idr() {
    let mut router = Router::new(0);
    assert!(router.on_video(delta(1, 0)).is_empty());
    assert_eq!(router.dropped_video(), 1);
    let actions = router.on_video(idr(1, 100));
    assert_eq!(describe(&actions), vec!["open e1 s0", "v100"]);
    assert_eq!(router.open_chunk(), Some(OpenChunk { epoch: 1, seq: 0 }));
}

#[test]
fn audio_waits_for_video_to_pass_its_pts() {
    let mut router = Router::new(0);
    router.on_video(idr(1, 0));
    assert!(router.on_audio(audio(0, 50)).is_empty());
    assert_eq!(router.queued_audio(), 1);
    let actions = router.on_video(delta(1, 49));
    assert_eq!(describe(&actions), vec!["v49"]);
    let actions = router.on_video(delta(1, 50));
    assert_eq!(describe(&actions), vec!["v50", "a0@50"]);
    assert_eq!(router.queued_audio(), 0);
}

#[test]
fn late_audio_is_appended_immediately() {
    let mut router = Router::new(0);
    router.on_video(idr(1, 0));
    router.on_video(delta(1, FRAME));
    let actions = router.on_audio(audio(0, 10));
    assert_eq!(describe(&actions), vec!["a0@10"]);
}

#[test]
fn idr_flushes_older_audio_then_rotates() {
    let mut router = Router::new(7);
    router.on_video(idr(1, 0));
    router.on_audio(audio(0, 900));
    router.on_audio(audio(1, 990));
    router.on_audio(audio(0, 1_000));
    router.on_audio(audio(0, 1_100));
    let actions = router.on_video(idr(1, 1_000));
    assert_eq!(
        describe(&actions),
        vec!["a0@900", "a1@990", "seal", "open e1 s8", "v1000", "a0@1000"]
    );
    assert_eq!(router.queued_audio(), 1);
}

#[test]
fn audio_before_the_first_chunk_is_discarded() {
    let mut router = Router::new(0);
    router.on_audio(audio(0, 10));
    router.on_audio(audio(0, 200));
    let actions = router.on_video(idr(1, 100));
    assert_eq!(describe(&actions), vec!["open e1 s0", "v100"]);
    assert_eq!(router.dropped_audio(), 1);
    assert_eq!(router.queued_audio(), 1);
}

#[test]
fn per_track_order_is_preserved() {
    let mut router = Router::new(0);
    router.on_video(idr(1, 0));
    for (track, pts) in [(0, 10), (1, 5), (0, 20), (1, 15), (0, 30)] {
        router.on_audio(audio(track, pts));
    }
    let actions = router.on_video(delta(1, 20));
    assert_eq!(
        describe(&actions),
        vec!["v20", "a0@10", "a1@5", "a0@20", "a1@15"]
    );
}

#[test]
fn end_epoch_seals_and_drops_queued_audio() {
    let mut router = Router::new(0);
    router.on_video(idr(1, 0));
    router.on_audio(audio(0, 500));
    let actions = router.end_epoch();
    assert_eq!(describe(&actions), vec!["seal"]);
    assert_eq!(router.open_chunk(), None);
    assert_eq!(router.queued_audio(), 0);
    assert!(router.end_epoch().is_empty());
}

#[test]
fn new_epoch_needs_its_own_parameter_sets() {
    let mut router = Router::new(0);
    router.on_video(idr(1, 0));
    router.end_epoch();
    assert!(router.on_video(video(2, 1_000, true, false)).is_empty());
    assert!(router.on_video(delta(2, 1_100)).is_empty());
    let actions = router.on_video(idr(2, 2_000));
    assert_eq!(describe(&actions), vec!["open e2 s1", "v2000"]);
    match &actions[0] {
        Action::Open { video, .. } => assert_eq!(video, &format(2)),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn idr_without_parameter_sets_reuses_the_epoch_format() {
    let mut router = Router::new(0);
    router.on_video(idr(3, 0));
    let actions = router.on_video(video(3, 1_000, true, false));
    assert_eq!(describe(&actions), vec!["seal", "open e3 s1", "v1000"]);
}

#[test]
fn delta_from_another_epoch_is_dropped() {
    let mut router = Router::new(0);
    router.on_video(idr(1, 0));
    assert!(router.on_video(delta(2, 10)).is_empty());
    assert_eq!(router.dropped_video(), 1);
}

#[test]
fn abort_drops_frames_until_the_next_idr() {
    let mut router = Router::new(0);
    router.on_video(idr(1, 0));
    router.abort_chunk();
    assert!(router.on_video(delta(1, 10)).is_empty());
    assert!(router.on_audio(audio(0, 5)).is_empty());
    let actions = router.on_video(idr(1, 20));
    assert_eq!(describe(&actions), vec!["open e1 s1", "v20"]);
}

#[test]
fn queue_capacity_drops_the_oldest() {
    let mut queue = AudioQueue::with_capacity(2);
    queue.push(audio(0, 1));
    queue.push(audio(0, 2));
    queue.push(audio(0, 3));
    assert_eq!(queue.len(), 2);
    assert_eq!(queue.dropped(), 1);
    let ready: Vec<i64> = queue.take_ready(10).iter().map(|a| a.pts).collect();
    assert_eq!(ready, vec![2, 3]);
    assert!(queue.is_empty());
}

#[test]
fn queue_boundaries_are_strict_and_inclusive() {
    let mut queue = AudioQueue::with_capacity(8);
    queue.push(audio(0, 10));
    queue.push(audio(0, 20));
    assert!(queue.take_before(10).is_empty());
    assert_eq!(queue.take_ready(10).len(), 1);
    assert_eq!(queue.discard_before(21), 1);
    assert_eq!(queue.clear(), 0);
}
