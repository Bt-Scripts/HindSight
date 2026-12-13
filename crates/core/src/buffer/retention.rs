use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::index::{ChunkKey, ChunkMeta};

struct Pin {
    id: u64,
    epoch: u32,
    seqs: RangeInclusive<u64>,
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

    pub fn pin(&self, epoch: u32, seqs: RangeInclusive<u64>) -> PinGuard {
        let id = self.state.next_id.fetch_add(1, Ordering::Relaxed);
        self.state.lock().push(Pin { id, epoch, seqs });
        PinGuard {
            state: Arc::clone(&self.state),
            id,
        }
    }

    pub fn is_pinned(&self, key: ChunkKey) -> bool {
        self.state
            .lock()
            .iter()
            .any(|pin| pin.epoch == key.epoch && pin.seqs.contains(&key.seq))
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
    newest_end_pts: i64,
    retention_100ns: i64,
    pins: &PinSet,
) -> Vec<ChunkKey> {
    let cutoff = newest_end_pts.saturating_sub(retention_100ns);
    let mut doomed: Vec<ChunkKey> = sealed
        .iter()
        .filter(|meta| meta.end_pts < cutoff)
        .map(|meta| meta.key)
        .filter(|key| !pins.is_pinned(*key))
        .collect();
    doomed.sort_unstable();
    doomed
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 10_000_000;

    fn meta(epoch: u32, seq: u64, start_s: i64, end_s: i64) -> ChunkMeta {
        ChunkMeta {
            key: ChunkKey { epoch, seq },
            start_pts: start_s * SECOND,
            end_pts: end_s * SECOND,
        }
    }

    fn two_second_chunks(epoch: u32, count: u64) -> Vec<ChunkMeta> {
        (0..count)
            .map(|i| meta(epoch, i, i as i64 * 2, i as i64 * 2 + 2))
            .collect()
    }

    #[test]
    fn deletes_only_chunks_wholly_older_than_retention() {
        let chunks = two_second_chunks(1, 10);
        let doomed = chunks_to_delete(&chunks, 20 * SECOND, 10 * SECOND, &PinSet::new());
        let seqs: Vec<u64> = doomed.iter().map(|k| k.seq).collect();
        assert_eq!(seqs, vec![0, 1, 2, 3]);
    }

    #[test]
    fn chunk_straddling_the_cutoff_is_kept() {
        let chunks = vec![meta(1, 0, 8, 12)];
        let doomed = chunks_to_delete(&chunks, 22 * SECOND, 10 * SECOND, &PinSet::new());
        assert!(doomed.is_empty());
        let doomed = chunks_to_delete(&chunks, 22 * SECOND + 1, 10 * SECOND, &PinSet::new());
        assert_eq!(doomed.len(), 1);
    }

    #[test]
    fn nothing_is_deleted_when_buffer_is_shorter_than_retention() {
        let chunks = two_second_chunks(1, 5);
        assert!(chunks_to_delete(&chunks, 10 * SECOND, 60 * SECOND, &PinSet::new()).is_empty());
    }

    #[test]
    fn empty_input_deletes_nothing() {
        assert!(chunks_to_delete(&[], 0, 0, &PinSet::new()).is_empty());
    }

    #[test]
    fn pinned_chunks_survive_and_are_released_on_drop() {
        let pins = PinSet::new();
        let chunks = two_second_chunks(1, 10);
        let guard = pins.pin(1, 1..=2);
        let doomed = chunks_to_delete(&chunks, 20 * SECOND, 10 * SECOND, &pins);
        let seqs: Vec<u64> = doomed.iter().map(|k| k.seq).collect();
        assert_eq!(seqs, vec![0, 3]);
        drop(guard);
        let doomed = chunks_to_delete(&chunks, 20 * SECOND, 10 * SECOND, &pins);
        assert_eq!(doomed.len(), 4);
    }

    #[test]
    fn overlapping_pins_are_refcounted() {
        let pins = PinSet::new();
        let key = ChunkKey { epoch: 1, seq: 5 };
        let first = pins.pin(1, 3..=6);
        let second = pins.pin(1, 5..=9);
        assert_eq!(pins.active_pins(), 2);
        drop(first);
        assert!(pins.is_pinned(key));
        drop(second);
        assert!(!pins.is_pinned(key));
        assert_eq!(pins.active_pins(), 0);
    }

    #[test]
    fn pins_are_scoped_to_their_epoch() {
        let pins = PinSet::new();
        let _guard = pins.pin(2, 0..=100);
        assert!(!pins.is_pinned(ChunkKey { epoch: 1, seq: 5 }));
        assert!(pins.is_pinned(ChunkKey { epoch: 2, seq: 5 }));
    }

    #[test]
    fn older_epochs_are_deleted_once_entirely_outside_retention() {
        let mut chunks = two_second_chunks(1, 3);
        chunks.extend((0..10).map(|i| meta(2, i, 100 + i as i64 * 2, 102 + i as i64 * 2)));
        let doomed = chunks_to_delete(&chunks, 120 * SECOND, 30 * SECOND, &PinSet::new());
        assert_eq!(doomed.len(), 3);
        assert!(doomed.iter().all(|k| k.epoch == 1));
        let doomed = chunks_to_delete(&chunks, 120 * SECOND, 119 * SECOND, &PinSet::new());
        assert!(doomed.is_empty());
    }

    #[test]
    fn pin_guard_can_outlive_the_set_handle() {
        let guard = PinSet::new().pin(1, 0..=1);
        drop(guard);
    }

    #[test]
    fn pins_work_across_threads() {
        let pins = PinSet::new();
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let pins = pins.clone();
                std::thread::spawn(move || {
                    let guard = pins.pin(1, i..=i + 1);
                    assert!(pins.is_pinned(ChunkKey { epoch: 1, seq: i }));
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
