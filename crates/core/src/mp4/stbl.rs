use super::boxes::{Be, container, full_box};
use super::error::Mp4Error;
use super::sample_entry::stsd_box;
use super::tables::{Run, TrackKind, TrackPlan};

pub fn needs_co64(max_offset: u64) -> bool {
    max_offset > u64::from(u32::MAX)
}

pub fn stts(deltas: &[u32]) -> Vec<u8> {
    let mut entries: Vec<(u32, u32)> = Vec::new();
    for &delta in deltas {
        match entries.last_mut() {
            Some((count, value)) if *value == delta => *count += 1,
            _ => entries.push((1, delta)),
        }
    }
    let mut body = Be::new();
    body.u32(entries.len() as u32);
    for (count, delta) in entries {
        body.u32(count).u32(delta);
    }
    full_box(b"stts", 0, 0, &body.into_vec())
}

pub fn stss(sync: &[u32]) -> Vec<u8> {
    let mut body = Be::new();
    body.u32(sync.len() as u32);
    for &number in sync {
        body.u32(number);
    }
    full_box(b"stss", 0, 0, &body.into_vec())
}

pub fn stsc(runs: &[Run]) -> Vec<u8> {
    let mut entries: Vec<(u32, u32)> = Vec::new();
    for (position, run) in runs.iter().enumerate() {
        if entries.last().map(|&(_, samples)| samples) != Some(run.samples) {
            entries.push((position as u32 + 1, run.samples));
        }
    }
    let mut body = Be::new();
    body.u32(entries.len() as u32);
    for (first_chunk, samples) in entries {
        body.u32(first_chunk).u32(samples).u32(1);
    }
    full_box(b"stsc", 0, 0, &body.into_vec())
}

pub fn stsz(sizes: &[u32]) -> Vec<u8> {
    let mut body = Be::new();
    body.u32(0).u32(sizes.len() as u32);
    for &size in sizes {
        body.u32(size);
    }
    full_box(b"stsz", 0, 0, &body.into_vec())
}

pub fn chunk_offsets(runs: &[Run], base: u64, wide: bool) -> Result<Vec<u8>, Mp4Error> {
    let mut body = Be::new();
    body.u32(runs.len() as u32);
    for run in runs {
        let offset = base
            .checked_add(run.offset)
            .ok_or(Mp4Error::OutOfRange("chunk offset"))?;
        if wide {
            body.u64(offset);
        } else {
            let narrow = u32::try_from(offset).map_err(|_| Mp4Error::OutOfRange("chunk offset"))?;
            body.u32(narrow);
        }
    }
    let kind = if wide { b"co64" } else { b"stco" };
    Ok(full_box(kind, 0, 0, &body.into_vec()))
}

pub fn stbl_box(
    track: &TrackPlan,
    entry: &[u8],
    base: u64,
    wide: bool,
) -> Result<Vec<u8>, Mp4Error> {
    let mut children = vec![stsd_box(entry), stts(&track.deltas)];
    if track.kind == TrackKind::Video {
        children.push(stss(&track.sync));
    }
    children.push(stsc(&track.runs));
    children.push(stsz(&track.sizes));
    children.push(chunk_offsets(&track.runs, base, wide)?);
    Ok(container(b"stbl", &children))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(bytes: &[u8]) -> Vec<u32> {
        bytes[12..]
            .chunks(4)
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    }

    fn runs(spec: &[(u32, u64)]) -> Vec<Run> {
        spec.iter()
            .map(|&(samples, offset)| Run { samples, offset })
            .collect()
    }

    #[test]
    fn stts_is_run_length_coded() {
        assert_eq!(
            words(&stts(&[1024, 1024, 1024, 1023, 1024])),
            vec![3, 3, 1024, 1, 1023, 1, 1024]
        );
        assert_eq!(words(&stts(&[])), vec![0]);
    }

    #[test]
    fn stss_lists_sample_numbers() {
        assert_eq!(words(&stss(&[1, 61, 121])), vec![3, 1, 61, 121]);
    }

    #[test]
    fn stsc_only_emits_entries_when_the_run_length_changes() {
        let table = stsc(&runs(&[(60, 0), (60, 1), (59, 2), (60, 3), (60, 4)]));
        assert_eq!(words(&table), vec![3, 1, 60, 1, 3, 59, 1, 4, 60, 1]);
        assert_eq!(words(&stsc(&[])), vec![0]);
    }

    #[test]
    fn stsz_has_zero_default_size_and_all_sizes() {
        assert_eq!(words(&stsz(&[5, 6, 7])), vec![0, 3, 5, 6, 7]);
    }

    #[test]
    fn narrow_offsets_use_stco_with_the_base_added() {
        let table = chunk_offsets(&runs(&[(1, 0), (1, 100)]), 1000, false).unwrap();
        assert_eq!(&table[4..8], b"stco");
        assert_eq!(words(&table), vec![2, 1000, 1100]);
    }

    #[test]
    fn wide_offsets_use_co64() {
        let big = u64::from(u32::MAX) + 10;
        let table = chunk_offsets(&runs(&[(1, 0), (1, 100)]), big, true).unwrap();
        assert_eq!(&table[4..8], b"co64");
        let tail = &table[16..];
        assert_eq!(u64::from_be_bytes(tail[..8].try_into().unwrap()), big);
        assert_eq!(
            u64::from_be_bytes(tail[8..16].try_into().unwrap()),
            big + 100
        );
    }

    #[test]
    fn narrow_table_refuses_offsets_past_four_gib() {
        let big = u64::from(u32::MAX);
        assert!(chunk_offsets(&runs(&[(1, 1)]), big, false).is_err());
        assert!(chunk_offsets(&runs(&[(1, 0)]), big, false).is_ok());
    }

    #[test]
    fn co64_threshold_is_exactly_past_u32_max() {
        assert!(!needs_co64(0));
        assert!(!needs_co64(u64::from(u32::MAX)));
        assert!(needs_co64(u64::from(u32::MAX) + 1));
    }
}
