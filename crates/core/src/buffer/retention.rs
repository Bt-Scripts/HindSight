use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::index::{ChunkKey, ChunkMeta};

struct Pin {
    id: u64,
    keys: RangeInclusive<ChunkKey>,
}

#[derive(Default)]
struct PinState {
    next_id: AtomicU64,
    pins: Mutex<Vec<Pin>>,
}

impl PinState {
    fn lock(&self) -> MutexGuard<'_, Vec<Pin>> {
        self.pins.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone, Default)]
pub struct PinSet {
    state: Arc<PinState>,
}

pub struct PinGuard {
    state: Arc<PinState>,
    id: u64,
}

impl PinSet {
    pub fn new() -> PinSet {
        PinSet::default()
    }

    pub fn pin(&self, keys: RangeInclusive<ChunkKey>) -> PinGuard {
        let id = self.state.next_id.fetch_add(1, Ordering::Relaxed);
        self.state.lock().push(Pin { id, keys });
        PinGuard {
            state: Arc::clone(&self.state),
            id,
        }
    }

    pub fn is_pinned(&self, key: ChunkKey) -> bool {
        self.state.lock().iter().any(|pin| pin.keys.contains(&key))
    }

    pub fn active_pins(&self) -> usize {
        self.state.lock().len()
    }
}

impl Drop for PinGuard {
    fn drop(&mut self) {
        self.state.lock().retain(|pin| pin.id != self.id);
    }
}

pub fn chunks_to_delete(
    sealed: &[ChunkMeta],
    retention_100ns: i64,
    pins: &PinSet,
) -> Vec<ChunkKey> {
    let mut newest_first: Vec<ChunkMeta> = sealed.to_vec();
    newest_first.sort_unstable_by_key(|meta| std::cmp::Reverse(meta.key));
    let mut covered = 0i64;
    let mut doomed: Vec<ChunkKey> = Vec::new();
    for meta in newest_first {
        if covered >= retention_100ns {
            doomed.push(meta.key);
        } else {
            covered = covered.saturating_add(meta.duration());
        }
    }
    doomed.retain(|key| !pins.is_pinned(*key));
    doomed.sort_unstable();
    doomed
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 10_000_000;

    fn key(epoch: u32, seq: u64) -> ChunkKey {
        ChunkKey { epoch, seq }
    }

    fn meta(epoch: u32, seq: u64, start_s: i64, end_s: i64) -> ChunkMeta {
        ChunkMeta {
            key: key(epoch, seq),
            start_pts: start_s * SECOND,
            end_pts: end_s * SECOND,
            format: 0,
        }
    }

    fn two_second_chunks(epoch: u32, first_seq: u64, count: u64, start_s: i64) -> Vec<ChunkMeta> {
        (0..count)
            .map(|i| {
                let start = start_s + i as i64 * 2;
                meta(epoch, first_seq + i, start, start + 2)
            })
            .collect()
    }

    fn seqs(keys: &[ChunkKey]) -> Vec<u64> {
        keys.iter().map(|k| k.seq).collect()
    }

    #[test]
    fn keeps_the_newest_chunks_covering_retention() {
        let chunks = two_second_chunks(1, 0, 10, 0);
        let doomed = chunks_to_delete(&chunks, 10 * SECOND, &PinSet::new());
        assert_eq!(seqs(&doomed), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn the_chunk_crossing_the_retention_line_is_kept() {
        let chunks = two_second_chunks(1, 0, 10, 0);
        let doomed = chunks_to_delete(&chunks, 9 * SECOND, &PinSet::new());
        assert_eq!(seqs(&doomed), vec![0, 1, 2, 3, 4]);
        let doomed = chunks_to_delete(&chunks, 10 * SECOND + 1, &PinSet::new());
        assert_eq!(seqs(&doomed), vec![0, 1, 2, 3]);
    }

    #[test]
    fn nothing_is_deleted_when_content_is_shorter_than_retention() {
        let chunks = two_second_chunks(1, 0, 5, 0);
        assert!(chunks_to_delete(&chunks, 60 * SECOND, &PinSet::new()).is_empty());
    }

    #[test]
    fn empty_input_deletes_nothing() {
        assert!(chunks_to_delete(&[], 0, &PinSet::new()).is_empty());
    }

    #[test]
    fn retention_counts_content_across_epochs_not_wall_time() {
        let mut chunks = two_second_chunks(1, 0, 4, 0);
        chunks.extend(two_second_chunks(2, 4, 3, 1_000));
        let doomed = chunks_to_delete(&chunks, 10 * SECOND, &PinSet::new());
        assert_eq!(doomed, vec![key(1, 0), key(1, 1)]);
    }

    #[test]
    fn whole_old_epochs_are_deleted_once_newer_content_covers_retention() {
        let mut chunks = two_second_chunks(1, 0, 3, 0);
        chunks.extend(two_second_chunks(2, 3, 2, 100));
        chunks.extend(two_second_chunks(3, 5, 10, 200));
        let doomed = chunks_to_delete(&chunks, 20 * SECOND, &PinSet::new());
        assert_eq!(doomed.len(), 5);
        assert!(doomed.iter().all(|k| k.epoch < 3));
    }

    #[test]
    fn incompatible_formats_follow_the_same_content_rule() {
        let mut chunks = two_second_chunks(1, 0, 3, 0);
        chunks.iter_mut().for_each(|m| m.format = 9);
        chunks.extend(two_second_chunks(2, 3, 3, 100));
        assert!(chunks_to_delete(&chunks, 12 * SECOND, &PinSet::new()).is_empty());
        let doomed = chunks_to_delete(&chunks, 6 * SECOND, &PinSet::new());
        assert_eq!(seqs(&doomed), vec![0, 1, 2]);
    }

    #[test]
    fn unsorted_input_is_handled() {
        let mut chunks = two_second_chunks(1, 0, 6, 0);
        chunks.reverse();
        let doomed = chunks_to_delete(&chunks, 4 * SECOND, &PinSet::new());
        assert_eq!(seqs(&doomed), vec![0, 1, 2, 3]);
    }

    #[test]
    fn pinned_chunks_survive_and_are_released_on_drop() {
        let pins = PinSet::new();
        let chunks = two_second_chunks(1, 0, 10, 0);
        let guard = pins.pin(key(1, 1)..=key(1, 2));
        let doomed = chunks_to_delete(&chunks, 12 * SECOND, &pins);
        assert_eq!(seqs(&doomed), vec![0, 3]);
        drop(guard);
        let doomed = chunks_to_delete(&chunks, 12 * SECOND, &pins);
        assert_eq!(doomed.len(), 4);
    }

    #[test]
    fn overlapping_pins_are_refcounted() {
        let pins = PinSet::new();
        let target = key(1, 5);
        let first = pins.pin(key(1, 3)..=key(1, 6));
        let second = pins.pin(key(1, 5)..=key(1, 9));
        assert_eq!(pins.active_pins(), 2);
        drop(first);
        assert!(pins.is_pinned(target));
        drop(second);
        assert!(!pins.is_pinned(target));
        assert_eq!(pins.active_pins(), 0);
    }

    #[test]
    fn pins_span_epochs_in_key_order() {
        let pins = PinSet::new();
        let _guard = pins.pin(key(1, 8)..=key(3, 2));
        assert!(!pins.is_pinned(key(1, 7)));
        assert!(pins.is_pinned(key(1, 9)));
        assert!(pins.is_pinned(key(2, 0)));
        assert!(pins.is_pinned(key(3, 2)));
        assert!(!pins.is_pinned(key(3, 3)));
    }

    #[test]
    fn pin_guard_can_outlive_the_set_handle() {
        let guard = PinSet::new().pin(key(1, 0)..=key(1, 1));
        drop(guard);
    }

    #[test]
    fn pins_work_across_threads() {
        let pins = PinSet::new();
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let pins = pins.clone();
                std::thread::spawn(move || {
                    let guard = pins.pin(key(1, i)..=key(1, i + 1));
                    assert!(pins.is_pinned(key(1, i)));
                    drop(guard);
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(pins.active_pins(), 0);
    }
}
