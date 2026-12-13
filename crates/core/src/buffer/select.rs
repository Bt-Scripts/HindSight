use thiserror::Error;

use super::epochs::{first_covering, joinable_run, recorded_100ns};
use super::index::{ChunkIndex, ChunkKey, ChunkMeta};
use super::retention::{PinGuard, PinSet};

pub const HUNDRED_NS_PER_SECOND: i64 = 10_000_000;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SelectError {
    #[error("no recorded data is available")]
    EmptyBuffer,
    #[error("requested duration must be positive")]
    ZeroRequest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub first: ChunkKey,
    pub last: ChunkKey,
    pub sealed: Vec<ChunkKey>,
    pub live: Option<ChunkIndex>,
    pub recorded_100ns: i64,
    pub truncated: bool,
}

impl Selection {
    pub fn covered_100ns(&self) -> i64 {
        self.recorded_100ns
    }

    pub fn epochs(&self) -> Vec<u32> {
        let mut epochs: Vec<u32> = self
            .sealed
            .iter()
            .chain(self.live.as_ref().map(ChunkIndex::key).as_ref())
            .map(|key| key.epoch)
            .collect();
        epochs.dedup();
        epochs
    }

    pub fn pin(&self, pins: &PinSet) -> PinGuard {
        pins.pin(self.first..=self.last)
    }
}

pub fn select(
    sealed: &[ChunkMeta],
    live: Option<&ChunkIndex>,
    requested_seconds: u32,
) -> Result<Selection, SelectError> {
    if requested_seconds == 0 {
        return Err(SelectError::ZeroRequest);
    }
    let live_meta = live
        .filter(|index| !index.samples.is_empty())
        .map(ChunkIndex::meta)
        .filter(|meta| !sealed.iter().any(|s| s.key == meta.key));
    let candidates = sorted_candidates(sealed, live_meta);
    let run = joinable_run(&candidates);
    if run.is_empty() {
        return Err(SelectError::EmptyBuffer);
    }
    let wanted = i64::from(requested_seconds) * HUNDRED_NS_PER_SECOND;
    let (first, truncated) = match first_covering(run, wanted) {
        Some(position) => (position, false),
        None => (0, true),
    };
    Ok(build_selection(&run[first..], live_meta, live, truncated))
}

fn sorted_candidates(sealed: &[ChunkMeta], live: Option<ChunkMeta>) -> Vec<ChunkMeta> {
    let mut candidates: Vec<ChunkMeta> = sealed.iter().copied().chain(live).collect();
    candidates.sort_by_key(|meta| meta.key);
    candidates.dedup_by_key(|meta| meta.key);
    candidates
}

fn build_selection(
    chosen: &[ChunkMeta],
    live_meta: Option<ChunkMeta>,
    live: Option<&ChunkIndex>,
    truncated: bool,
) -> Selection {
    let live_key = live_meta.map(|meta| meta.key);
    let is_live = |meta: &ChunkMeta| Some(meta.key) == live_key;
    let has_live = chosen.iter().any(is_live);
    let first = chosen.first().map(|meta| meta.key);
    let last = chosen.last().map(|meta| meta.key);
    let fallback = ChunkKey { epoch: 0, seq: 0 };
    Selection {
        first: first.unwrap_or(fallback),
        last: last.unwrap_or(fallback),
        sealed: chosen
            .iter()
            .filter(|meta| !is_live(meta))
            .map(|meta| meta.key)
            .collect(),
        live: if has_live { live.cloned() } else { None },
        recorded_100ns: recorded_100ns(chosen),
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::index::{ChunkIndex, SampleEntry, TrackId, VideoFormat, format_fingerprint};

    const SECOND: i64 = HUNDRED_NS_PER_SECOND;

    fn format() -> VideoFormat {
        VideoFormat {
            width: 1,
            height: 1,
            sps: vec![],
            pps: vec![],
        }
    }

    fn fingerprint() -> u64 {
        format_fingerprint(&format(), &[])
    }

    fn meta(epoch: u32, seq: u64, start_s: i64) -> ChunkMeta {
        ChunkMeta {
            key: ChunkKey { epoch, seq },
            start_pts: start_s * SECOND,
            end_pts: (start_s + 2) * SECOND,
            format: fingerprint(),
        }
    }

    fn buffer(epoch: u32, first_seq: u64, count: u64, first_start_s: i64) -> Vec<ChunkMeta> {
        (0..count)
            .map(|i| meta(epoch, first_seq + i, first_start_s + 2 * i as i64))
            .collect()
    }

    fn live(epoch: u32, seq: u64, start_s: i64) -> ChunkIndex {
        ChunkIndex {
            epoch,
            seq,
            start_pts: start_s * SECOND,
            end_pts: start_s * SECOND + SECOND / 2,
            video: format(),
            audio: vec![],
            samples: vec![SampleEntry {
                track: TrackId::Video,
                offset: 0,
                size: 1,
                pts: start_s * SECOND,
                duration: 1,
                keyframe: true,
            }],
        }
    }

    fn keys(selection: &Selection) -> Vec<(u32, u64)> {
        selection.sealed.iter().map(|k| (k.epoch, k.seq)).collect()
    }

    fn seqs(selection: &Selection) -> Vec<u64> {
        selection.sealed.iter().map(|k| k.seq).collect()
    }

    #[test]
    fn empty_buffer_is_an_error() {
        assert_eq!(select(&[], None, 10), Err(SelectError::EmptyBuffer));
    }

    #[test]
    fn zero_seconds_is_an_error() {
        let chunks = buffer(1, 0, 3, 0);
        assert_eq!(select(&chunks, None, 0), Err(SelectError::ZeroRequest));
    }

    #[test]
    fn picks_the_newest_chunks_covering_the_request() {
        let chunks = buffer(1, 0, 20, 0);
        let selection = select(&chunks, None, 15).unwrap();
        assert_eq!(selection.sealed.first().map(|k| k.seq), Some(12));
        assert_eq!(selection.sealed.last().map(|k| k.seq), Some(19));
        assert_eq!(selection.covered_100ns(), 16 * SECOND);
        assert!(!selection.truncated);
    }

    #[test]
    fn exact_coverage_is_accepted() {
        let chunks = buffer(1, 0, 10, 0);
        let selection = select(&chunks, None, 10).unwrap();
        assert_eq!(selection.first.seq, 5);
        assert_eq!(selection.covered_100ns(), 10 * SECOND);
        assert!(!selection.truncated);
    }

    #[test]
    fn request_longer_than_buffer_is_truncated_to_first_chunk() {
        let chunks = buffer(1, 5, 4, 0);
        let selection = select(&chunks, None, 600).unwrap();
        assert_eq!(seqs(&selection), vec![5, 6, 7, 8]);
        assert!(selection.truncated);
        assert_eq!(selection.covered_100ns(), 8 * SECOND);
    }

    #[test]
    fn single_chunk_is_selected() {
        let chunks = buffer(1, 0, 1, 0);
        let selection = select(&chunks, None, 1).unwrap();
        assert_eq!(seqs(&selection), vec![0]);
        assert!(!selection.truncated);
        assert!(select(&chunks, None, 30).unwrap().truncated);
    }

    #[test]
    fn compatible_epochs_are_walked_back_by_recorded_content() {
        let mut chunks = buffer(1, 0, 5, 0);
        chunks.extend(buffer(2, 5, 3, 500));
        let selection = select(&chunks, None, 9).unwrap();
        assert_eq!(
            keys(&selection),
            vec![(1, 3), (1, 4), (2, 5), (2, 6), (2, 7)]
        );
        assert_eq!(selection.covered_100ns(), 10 * SECOND);
        assert_eq!(selection.epochs(), vec![1, 2]);
        assert!(!selection.truncated);
    }

    #[test]
    fn whole_joinable_run_is_used_when_the_request_exceeds_it() {
        let mut chunks = buffer(1, 0, 10, 0);
        chunks.extend(buffer(2, 10, 3, 100));
        let selection = select(&chunks, None, 60).unwrap();
        assert_eq!(selection.sealed.len(), 13);
        assert_eq!(selection.covered_100ns(), 26 * SECOND);
        assert!(selection.truncated);
    }

    #[test]
    fn a_format_change_stops_the_walk() {
        let mut chunks = buffer(1, 0, 10, 0);
        chunks.iter_mut().for_each(|m| m.format ^= 1);
        chunks.extend(buffer(2, 10, 3, 20));
        let selection = select(&chunks, None, 20).unwrap();
        assert_eq!(selection.epochs(), vec![2]);
        assert_eq!(seqs(&selection), vec![10, 11, 12]);
        assert!(selection.truncated);
    }

    #[test]
    fn sequence_gaps_inside_the_run_are_joined() {
        let mut chunks = buffer(1, 0, 3, 0);
        chunks.extend(buffer(1, 5, 3, 20));
        let selection = select(&chunks, None, 60).unwrap();
        assert_eq!(seqs(&selection), vec![0, 1, 2, 5, 6, 7]);
        assert!(selection.truncated);
    }

    #[test]
    fn unsorted_input_is_handled() {
        let mut chunks = buffer(1, 0, 6, 0);
        chunks.reverse();
        let selection = select(&chunks, None, 5).unwrap();
        assert_eq!(seqs(&selection), vec![3, 4, 5]);
    }

    #[test]
    fn live_snapshot_is_appended_after_sealed_chunks() {
        let chunks = buffer(1, 0, 5, 0);
        let live = live(1, 5, 10);
        let selection = select(&chunks, Some(&live), 4).unwrap();
        assert_eq!(seqs(&selection), vec![3, 4]);
        assert_eq!(selection.live.as_ref().map(|l| l.seq), Some(5));
        assert_eq!(selection.covered_100ns(), 4 * SECOND + SECOND / 2);
        assert_eq!((selection.first.seq, selection.last.seq), (3, 5));
    }

    #[test]
    fn short_request_takes_the_last_sealed_chunk_and_the_live_one() {
        let chunks = buffer(1, 0, 5, 0);
        let live = live(1, 5, 10);
        let selection = select(&chunks, Some(&live), 1).unwrap();
        assert_eq!(seqs(&selection), vec![4]);
        assert!(selection.live.is_some());
    }

    #[test]
    fn live_snapshot_alone_is_selectable() {
        let live = live(1, 0, 0);
        let selection = select(&[], Some(&live), 5).unwrap();
        assert!(selection.truncated);
        assert!(selection.sealed.is_empty());
        assert!(selection.live.is_some());
    }

    #[test]
    fn empty_live_snapshot_is_ignored() {
        let mut live = live(1, 5, 10);
        live.samples.clear();
        assert_eq!(select(&[], Some(&live), 5), Err(SelectError::EmptyBuffer));
    }

    #[test]
    fn live_snapshot_of_a_newer_epoch_joins_older_epochs() {
        let chunks = buffer(1, 0, 5, 0);
        let live = live(2, 5, 200);
        let selection = select(&chunks, Some(&live), 3).unwrap();
        assert_eq!(keys(&selection), vec![(1, 3), (1, 4)]);
        assert_eq!(selection.live.as_ref().map(|l| l.epoch), Some(2));
        assert_eq!(selection.epochs(), vec![1, 2]);
    }

    #[test]
    fn live_snapshot_with_a_new_format_hides_older_epochs() {
        let chunks = buffer(1, 0, 5, 0);
        let mut live = live(2, 5, 20);
        live.video.width = 2;
        let selection = select(&chunks, Some(&live), 10).unwrap();
        assert!(selection.sealed.is_empty());
        assert!(selection.truncated);
    }

    #[test]
    fn live_snapshot_duplicating_a_sealed_chunk_is_ignored() {
        let chunks = buffer(1, 0, 3, 0);
        let live = live(1, 2, 4);
        let selection = select(&chunks, Some(&live), 2).unwrap();
        assert!(selection.live.is_none());
        assert_eq!(seqs(&selection), vec![2]);
    }

    #[test]
    fn pin_covers_the_selected_range_across_epochs() {
        let mut chunks = buffer(1, 0, 3, 0);
        chunks.extend(buffer(2, 3, 2, 100));
        let live = live(3, 5, 200);
        let selection = select(&chunks, Some(&live), 6).unwrap();
        let pins = PinSet::new();
        let guard = selection.pin(&pins);
        for key in [(1, 2), (2, 3), (2, 4), (3, 5)] {
            let key = ChunkKey {
                epoch: key.0,
                seq: key.1,
            };
            assert!(pins.is_pinned(key), "{key:?}");
        }
        assert!(!pins.is_pinned(ChunkKey { epoch: 1, seq: 1 }));
        drop(guard);
        assert_eq!(pins.active_pins(), 0);
    }
}
