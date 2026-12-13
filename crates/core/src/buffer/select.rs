use thiserror::Error;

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
    pub epoch: u32,
    pub sealed: Vec<ChunkKey>,
    pub live: Option<ChunkIndex>,
    pub start_pts: i64,
    pub end_pts: i64,
    pub truncated: bool,
}

impl Selection {
    pub fn covered_100ns(&self) -> i64 {
        self.end_pts - self.start_pts
    }

    pub fn first_seq(&self) -> u64 {
        self.sealed
            .first()
            .map(|key| key.seq)
            .or_else(|| self.live.as_ref().map(|index| index.seq))
            .unwrap_or(0)
    }

    pub fn last_seq(&self) -> u64 {
        self.live
            .as_ref()
            .map(|index| index.seq)
            .or_else(|| self.sealed.last().map(|key| key.seq))
            .unwrap_or(0)
    }

    pub fn pin(&self, pins: &PinSet) -> PinGuard {
        pins.pin(self.epoch, self.first_seq()..=self.last_seq())
    }
}

#[derive(Clone, Copy)]
struct Candidate {
    key: ChunkKey,
    start_pts: i64,
    end_pts: i64,
    is_live: bool,
}

pub fn select(
    sealed: &[ChunkMeta],
    live: Option<&ChunkIndex>,
    now_pts: i64,
    requested_seconds: u32,
) -> Result<Selection, SelectError> {
    if requested_seconds == 0 {
        return Err(SelectError::ZeroRequest);
    }
    let candidates = newest_epoch_candidates(sealed, live)?;
    let run = newest_contiguous_run(&candidates);
    let target = now_pts.saturating_sub(i64::from(requested_seconds) * HUNDRED_NS_PER_SECOND);
    let (first, truncated) = match run.iter().rposition(|c| c.start_pts <= target) {
        Some(position) => (position, false),
        None => (0, true),
    };
    Ok(build_selection(&run[first..], live, truncated))
}

fn newest_epoch_candidates(
    sealed: &[ChunkMeta],
    live: Option<&ChunkIndex>,
) -> Result<Vec<Candidate>, SelectError> {
    let mut candidates: Vec<Candidate> = sealed
        .iter()
        .map(|meta| Candidate {
            key: meta.key,
            start_pts: meta.start_pts,
            end_pts: meta.end_pts,
            is_live: false,
        })
        .collect();
    if let Some(index) = live.filter(|index| !index.samples.is_empty())
        && !candidates.iter().any(|c| c.key == index.key())
    {
        candidates.push(Candidate {
            key: index.key(),
            start_pts: index.start_pts,
            end_pts: index.end_pts,
            is_live: true,
        });
    }
    let newest = candidates
        .iter()
        .map(|c| c.key.epoch)
        .max()
        .ok_or(SelectError::EmptyBuffer)?;
    candidates.retain(|c| c.key.epoch == newest);
    candidates.sort_by_key(|c| c.key);
    candidates.dedup_by_key(|c| c.key);
    Ok(candidates)
}

fn newest_contiguous_run(sorted: &[Candidate]) -> &[Candidate] {
    let mut first = sorted.len().saturating_sub(1);
    while first > 0 && sorted[first - 1].key.seq.checked_add(1) == Some(sorted[first].key.seq) {
        first -= 1;
    }
    &sorted[first..]
}

fn build_selection(chosen: &[Candidate], live: Option<&ChunkIndex>, truncated: bool) -> Selection {
    let first = chosen[0];
    let last = chosen[chosen.len() - 1];
    let has_live = last.is_live;
    Selection {
        epoch: first.key.epoch,
        sealed: chosen
            .iter()
            .filter(|c| !c.is_live)
            .map(|c| c.key)
            .collect(),
        live: if has_live { live.cloned() } else { None },
        start_pts: first.start_pts,
        end_pts: last.end_pts,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::index::{ChunkIndex, SampleEntry, TrackId, VideoFormat};

    const SECOND: i64 = HUNDRED_NS_PER_SECOND;

    fn meta(epoch: u32, seq: u64, start_s: i64) -> ChunkMeta {
        ChunkMeta {
            key: ChunkKey { epoch, seq },
            start_pts: start_s * SECOND,
            end_pts: (start_s + 2) * SECOND,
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
            video: VideoFormat {
                width: 1,
                height: 1,
                sps: vec![],
                pps: vec![],
            },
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

    fn seqs(selection: &Selection) -> Vec<u64> {
        selection.sealed.iter().map(|k| k.seq).collect()
    }

    #[test]
    fn empty_buffer_is_an_error() {
        assert_eq!(
            select(&[], None, 100 * SECOND, 10),
            Err(SelectError::EmptyBuffer)
        );
    }

    #[test]
    fn zero_seconds_is_an_error() {
        let chunks = buffer(1, 0, 3, 0);
        assert_eq!(
            select(&chunks, None, 6 * SECOND, 0),
            Err(SelectError::ZeroRequest)
        );
    }

    #[test]
    fn picks_latest_chunk_starting_at_or_before_the_target() {
        let chunks = buffer(1, 0, 20, 0);
        let selection = select(&chunks, None, 40 * SECOND, 15).unwrap();
        assert_eq!(selection.sealed.first().map(|k| k.seq), Some(12));
        assert_eq!(selection.sealed.last().map(|k| k.seq), Some(19));
        assert_eq!(selection.start_pts, 24 * SECOND);
        assert_eq!(selection.covered_100ns(), 16 * SECOND);
        assert!(!selection.truncated);
    }

    #[test]
    fn exact_boundary_start_is_accepted() {
        let chunks = buffer(1, 0, 10, 0);
        let selection = select(&chunks, None, 20 * SECOND, 10).unwrap();
        assert_eq!(selection.start_pts, 10 * SECOND);
        assert!(!selection.truncated);
    }

    #[test]
    fn request_longer_than_buffer_is_truncated_to_first_chunk() {
        let chunks = buffer(1, 5, 4, 0);
        let selection = select(&chunks, None, 8 * SECOND, 600).unwrap();
        assert_eq!(seqs(&selection), vec![5, 6, 7, 8]);
        assert!(selection.truncated);
        assert_eq!(selection.covered_100ns(), 8 * SECOND);
    }

    #[test]
    fn single_chunk_is_selected() {
        let chunks = buffer(1, 0, 1, 0);
        let selection = select(&chunks, None, 2 * SECOND, 1).unwrap();
        assert_eq!(seqs(&selection), vec![0]);
        assert!(!selection.truncated);
        let longer = select(&chunks, None, 2 * SECOND, 30).unwrap();
        assert!(longer.truncated);
    }

    #[test]
    fn only_the_newest_epoch_is_used() {
        let mut chunks = buffer(1, 0, 10, 0);
        chunks.extend(buffer(2, 0, 3, 20));
        let selection = select(&chunks, None, 26 * SECOND, 20).unwrap();
        assert_eq!(selection.epoch, 2);
        assert_eq!(seqs(&selection), vec![0, 1, 2]);
        assert!(selection.truncated);
    }

    #[test]
    fn epoch_order_wins_over_time_order() {
        let mut chunks = buffer(1, 0, 3, 100);
        chunks.extend(buffer(2, 0, 2, 0));
        let selection = select(&chunks, None, 4 * SECOND, 2).unwrap();
        assert_eq!(selection.epoch, 2);
    }

    #[test]
    fn unsorted_input_is_handled() {
        let mut chunks = buffer(1, 0, 6, 0);
        chunks.reverse();
        let selection = select(&chunks, None, 12 * SECOND, 5).unwrap();
        assert_eq!(seqs(&selection), vec![3, 4, 5]);
    }

    #[test]
    fn live_snapshot_is_appended_after_sealed_chunks() {
        let chunks = buffer(1, 0, 5, 0);
        let live = live(1, 5, 10);
        let selection = select(&chunks, Some(&live), 10 * SECOND + SECOND / 2, 4).unwrap();
        assert_eq!(seqs(&selection), vec![3, 4]);
        assert_eq!(selection.live.as_ref().map(|l| l.seq), Some(5));
        assert_eq!(selection.end_pts, live.end_pts);
        assert_eq!((selection.first_seq(), selection.last_seq()), (3, 5));
    }

    #[test]
    fn live_snapshot_can_be_the_start_chunk() {
        let chunks = buffer(1, 0, 5, 0);
        let live = live(1, 5, 10);
        let selection = select(&chunks, Some(&live), 11 * SECOND, 1).unwrap();
        assert!(selection.sealed.is_empty());
        assert_eq!((selection.first_seq(), selection.last_seq()), (5, 5));
    }

    #[test]
    fn live_snapshot_alone_is_selectable() {
        let live = live(1, 0, 0);
        let selection = select(&[], Some(&live), SECOND, 5).unwrap();
        assert!(selection.truncated);
        assert!(selection.sealed.is_empty());
        assert!(selection.live.is_some());
    }

    #[test]
    fn empty_live_snapshot_is_ignored() {
        let mut live = live(1, 5, 10);
        live.samples.clear();
        assert_eq!(
            select(&[], Some(&live), 10 * SECOND, 5),
            Err(SelectError::EmptyBuffer)
        );
    }

    #[test]
    fn live_snapshot_of_a_newer_epoch_hides_older_epochs() {
        let chunks = buffer(1, 0, 5, 0);
        let live = live(2, 0, 20);
        let selection = select(&chunks, Some(&live), 20 * SECOND, 10).unwrap();
        assert_eq!(selection.epoch, 2);
        assert!(selection.sealed.is_empty());
    }

    #[test]
    fn live_snapshot_duplicating_a_sealed_chunk_is_ignored() {
        let chunks = buffer(1, 0, 3, 0);
        let live = live(1, 2, 4);
        let selection = select(&chunks, Some(&live), 6 * SECOND, 2).unwrap();
        assert!(selection.live.is_none());
        assert_eq!(seqs(&selection), vec![2]);
    }

    #[test]
    fn sequence_gap_limits_selection_to_the_contiguous_tail() {
        let mut chunks = buffer(1, 0, 3, 0);
        chunks.extend(buffer(1, 5, 3, 20));
        let selection = select(&chunks, None, 26 * SECOND, 60).unwrap();
        assert_eq!(seqs(&selection), vec![5, 6, 7]);
        assert!(selection.truncated);
    }

    #[test]
    fn pin_covers_the_selected_range() {
        let chunks = buffer(1, 0, 5, 0);
        let live = live(1, 5, 10);
        let selection = select(&chunks, Some(&live), 10 * SECOND, 4).unwrap();
        let pins = PinSet::new();
        let guard = selection.pin(&pins);
        for seq in 3..=5 {
            assert!(pins.is_pinned(ChunkKey { epoch: 1, seq }));
        }
        assert!(!pins.is_pinned(ChunkKey { epoch: 1, seq: 2 }));
        drop(guard);
        assert_eq!(pins.active_pins(), 0);
    }
}
