use super::boxes::{Be, mp4_box};
use super::error::Mp4Error;
use super::moov::build_moov;
use super::plan::ClipPlan;
use super::stbl::needs_co64;
use super::tables::{Layout, TrackPlan};

const MAJOR_BRAND: &[u8; 4] = b"isom";
const MINOR_VERSION: u32 = 0x200;
const COMPATIBLE_BRANDS: [&[u8; 4]; 4] = [b"isom", b"iso2", b"avc1", b"mp41"];
const SMALL_MDAT_HEADER: u64 = 8;
const LARGE_MDAT_HEADER: u64 = 16;

#[derive(Clone, Debug)]
pub struct Head {
    pub bytes: Vec<u8>,
    pub wide_tracks: usize,
    pub payload_start: u64,
}

pub fn ftyp() -> Vec<u8> {
    let mut body = Be::new();
    body.bytes(MAJOR_BRAND).u32(MINOR_VERSION);
    for brand in COMPATIBLE_BRANDS {
        body.bytes(brand);
    }
    mp4_box(b"ftyp", &body.into_vec())
}

pub fn mdat_header(payload_len: u64) -> Vec<u8> {
    let small_total = payload_len.saturating_add(SMALL_MDAT_HEADER);
    match u32::try_from(small_total) {
        Ok(size) => {
            let mut header = Be::new();
            header.u32(size).bytes(b"mdat");
            header.into_vec()
        }
        Err(_) => {
            let mut header = Be::new();
            header.u32(1).bytes(b"mdat");
            header.u64(payload_len.saturating_add(LARGE_MDAT_HEADER));
            header.into_vec()
        }
    }
}

pub fn widen_tracks(payload_start: u64, tracks: &[TrackPlan], current: &[bool]) -> Vec<bool> {
    tracks
        .iter()
        .zip(current)
        .map(|(track, &wide)| {
            let max_offset = track
                .runs
                .last()
                .map_or(0, |run| payload_start.saturating_add(run.offset));
            wide || needs_co64(max_offset)
        })
        .collect()
}

pub fn build_head(plan: &ClipPlan, layout: &Layout) -> Result<Head, Mp4Error> {
    let ftyp = ftyp();
    let mdat = mdat_header(layout.payload_len);
    let mut wide = widen_tracks(0, &layout.tracks, &vec![false; layout.tracks.len()]);
    loop {
        let moov_len = build_moov(plan, layout, 0, &wide)?.len() as u64;
        let payload_start = ftyp.len() as u64 + moov_len + mdat.len() as u64;
        let next = widen_tracks(payload_start, &layout.tracks, &wide);
        if next == wide {
            let moov = build_moov(plan, layout, payload_start, &wide)?;
            let mut bytes = ftyp;
            bytes.extend_from_slice(&moov);
            bytes.extend_from_slice(&mdat);
            let wide_tracks = wide.iter().filter(|&&w| w).count();
            return Ok(Head {
                bytes,
                wide_tracks,
                payload_start,
            });
        }
        wide = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4::fixtures::empty_plan;
    use crate::mp4::tables::{Edit, Run, TrackKind};

    fn track(kind: TrackKind, track_id: u32, run_offsets: &[u64]) -> TrackPlan {
        TrackPlan {
            kind,
            track_id,
            timescale: 48_000,
            sizes: vec![1; run_offsets.len()],
            deltas: vec![1024; run_offsets.len()],
            sync: if kind == TrackKind::Video {
                vec![1]
            } else {
                vec![]
            },
            runs: run_offsets
                .iter()
                .map(|&offset| Run { samples: 1, offset })
                .collect(),
            media_duration: 1024 * run_offsets.len() as u64,
            edits: vec![Edit {
                segment_duration: 21,
                media_time: 0,
            }],
        }
    }

    fn layout(tracks: Vec<TrackPlan>, payload_len: u64) -> Layout {
        Layout {
            tracks,
            copies: vec![],
            payload_len,
        }
    }

    #[test]
    fn ftyp_lists_the_required_brands() {
        let bytes = ftyp();
        assert_eq!(&bytes[4..12], b"ftypisom");
        assert_eq!(&bytes[12..16], &0x200u32.to_be_bytes());
        assert_eq!(&bytes[16..], b"isomiso2avc1mp41");
    }

    #[test]
    fn mdat_header_switches_to_largesize_when_needed() {
        let small = mdat_header(100);
        assert_eq!(small.len(), 8);
        assert_eq!(&small[..4], &108u32.to_be_bytes());
        let edge = mdat_header(u64::from(u32::MAX) - 8);
        assert_eq!(edge.len(), 8);
        let large = mdat_header(u64::from(u32::MAX) - 7);
        assert_eq!(large.len(), 16);
        assert_eq!(&large[..4], &1u32.to_be_bytes());
        assert_eq!(&large[8..], &(u64::from(u32::MAX) - 7 + 16).to_be_bytes());
    }

    #[test]
    fn small_files_keep_stco_everywhere() {
        let plan = empty_plan();
        let layout = layout(vec![track(TrackKind::Video, 1, &[0, 100])], 200);
        let head = build_head(&plan, &layout).unwrap();
        assert_eq!(head.wide_tracks, 0);
        assert!(head.bytes.windows(4).any(|w| w == b"stco"));
        assert!(!head.bytes.windows(4).any(|w| w == b"co64"));
        assert_eq!(head.payload_start, head.bytes.len() as u64);
    }

    #[test]
    fn only_tracks_with_offsets_past_four_gib_become_co64() {
        let plan = empty_plan();
        let far = u64::from(u32::MAX) + 1_000_000;
        let layout = layout(
            vec![
                track(TrackKind::Video, 1, &[0, far]),
                track(TrackKind::Audio(0), 2, &[10, 20]),
            ],
            far + 100,
        );
        let head = build_head(&plan, &layout).unwrap();
        assert_eq!(head.wide_tracks, 1);
        let co64 = head.bytes.windows(4).filter(|w| *w == b"co64").count();
        let stco = head.bytes.windows(4).filter(|w| *w == b"stco").count();
        assert_eq!((co64, stco), (1, 1));
    }

    #[test]
    fn offset_just_below_the_limit_stays_narrow_and_just_above_widens() {
        let plan = empty_plan();
        let probe = layout(vec![track(TrackKind::Video, 1, &[0])], 10);
        let start = build_head(&plan, &probe).unwrap().payload_start;
        let limit = u64::from(u32::MAX);
        let below = layout(
            vec![track(TrackKind::Video, 1, &[0, limit - start - 16])],
            limit,
        );
        let narrow = build_head(&plan, &below).unwrap();
        assert_eq!(narrow.wide_tracks, 0);
        let above = layout(
            vec![track(TrackKind::Video, 1, &[0, limit - start + 100])],
            limit + 200,
        );
        assert_eq!(build_head(&plan, &above).unwrap().wide_tracks, 1);
    }

    #[test]
    fn widening_is_monotone_and_uses_the_final_payload_start() {
        let tracks = vec![track(TrackKind::Video, 1, &[0, 10])];
        let edge = u64::from(u32::MAX) - 10;
        assert_eq!(widen_tracks(edge, &tracks, &[false]), vec![false]);
        assert_eq!(widen_tracks(edge + 1, &tracks, &[false]), vec![true]);
        assert_eq!(widen_tracks(0, &tracks, &[true]), vec![true]);
    }
}
