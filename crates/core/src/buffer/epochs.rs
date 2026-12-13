use super::index::ChunkMeta;

pub fn joinable_run(sorted: &[ChunkMeta]) -> &[ChunkMeta] {
    let Some(newest) = sorted.last() else {
        return sorted;
    };
    let first = sorted
        .iter()
        .rposition(|meta| meta.format != newest.format)
        .map_or(0, |position| position + 1);
    &sorted[first..]
}

pub fn recorded_100ns(metas: &[ChunkMeta]) -> i64 {
    metas
        .iter()
        .map(ChunkMeta::duration)
        .fold(0, i64::saturating_add)
}

pub fn first_covering(metas: &[ChunkMeta], wanted_100ns: i64) -> Option<usize> {
    let mut covered = 0i64;
    for (position, meta) in metas.iter().enumerate().rev() {
        covered = covered.saturating_add(meta.duration());
        if covered >= wanted_100ns {
            return Some(position);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::index::ChunkKey;

    const SECOND: i64 = 10_000_000;

    fn meta(epoch: u32, seq: u64, format: u64) -> ChunkMeta {
        let start = seq as i64 * 2 * SECOND + i64::from(epoch) * 1000 * SECOND;
        ChunkMeta {
            key: ChunkKey { epoch, seq },
            start_pts: start,
            end_pts: start + 2 * SECOND,
            format,
        }
    }

    fn epochs(run: &[ChunkMeta]) -> Vec<u32> {
        run.iter().map(|m| m.key.epoch).collect()
    }

    #[test]
    fn empty_input_gives_an_empty_run() {
        assert!(joinable_run(&[]).is_empty());
    }

    #[test]
    fn compatible_epochs_are_joined() {
        let metas = [meta(1, 0, 7), meta(1, 1, 7), meta(2, 2, 7), meta(3, 3, 7)];
        assert_eq!(epochs(joinable_run(&metas)), vec![1, 1, 2, 3]);
    }

    #[test]
    fn a_format_change_ends_the_run() {
        let metas = [meta(1, 0, 7), meta(2, 1, 8), meta(3, 2, 8)];
        assert_eq!(epochs(joinable_run(&metas)), vec![2, 3]);
    }

    #[test]
    fn an_older_matching_format_beyond_a_change_is_not_joined() {
        let metas = [meta(1, 0, 7), meta(2, 1, 8), meta(3, 2, 7)];
        assert_eq!(epochs(joinable_run(&metas)), vec![3]);
    }

    #[test]
    fn recorded_duration_sums_chunk_durations_not_wall_time() {
        let metas = [meta(1, 0, 7), meta(5, 1, 7)];
        assert_eq!(recorded_100ns(&metas), 4 * SECOND);
    }

    #[test]
    fn first_covering_walks_back_by_content() {
        let metas = [meta(1, 0, 7), meta(2, 1, 7), meta(3, 2, 7)];
        assert_eq!(first_covering(&metas, 1), Some(2));
        assert_eq!(first_covering(&metas, 2 * SECOND), Some(2));
        assert_eq!(first_covering(&metas, 2 * SECOND + 1), Some(1));
        assert_eq!(first_covering(&metas, 6 * SECOND), Some(0));
        assert_eq!(first_covering(&metas, 6 * SECOND + 1), None);
    }
}
