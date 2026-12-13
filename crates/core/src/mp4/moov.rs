use super::boxes::{Be, container, full_box, mp4_box};
use super::error::Mp4Error;
use super::plan::ClipPlan;
use super::sample_entry::{avc1_entry, mp4a_entry};
use super::stbl::stbl_box;
use super::tables::{Edit, Layout, TrackKind, TrackPlan};
use super::timing::MOVIE_TIMESCALE;

const MP4_EPOCH_OFFSET_SECS: u64 = 2_082_844_800;
const LANGUAGE_UNDETERMINED: u16 = 0x55C4;
const TRACK_FLAGS_ENABLED_IN_MOVIE: u32 = 0x07;
const FULL_VOLUME: u16 = 0x0100;
const MAX_MOOV_BYTES: usize = 1 << 30;

fn mp4_time(plan: &ClipPlan) -> u32 {
    let secs = plan.created_unix_secs.saturating_add(MP4_EPOCH_OFFSET_SECS);
    u32::try_from(secs).unwrap_or(u32::MAX)
}

fn to_u32(value: u64, what: &'static str) -> Result<u32, Mp4Error> {
    u32::try_from(value).map_err(|_| Mp4Error::OutOfRange(what))
}

pub fn track_name(kind: TrackKind) -> String {
    match kind {
        TrackKind::Video => "Hindsight Video".to_string(),
        TrackKind::Audio(0) => "Desktop Audio".to_string(),
        TrackKind::Audio(1) => "Microphone".to_string(),
        TrackKind::Audio(n) => format!("Audio {}", n + 1),
    }
}

pub fn build_moov(
    plan: &ClipPlan,
    layout: &Layout,
    base: u64,
    wide: &[bool],
) -> Result<Vec<u8>, Mp4Error> {
    let movie_duration = layout
        .tracks
        .iter()
        .map(TrackPlan::presentation_duration)
        .max()
        .unwrap_or(0);
    let next_track_id = layout.tracks.len() as u32 + 1;
    let mut children = vec![mvhd(plan, movie_duration, next_track_id)?];
    for (track, &use_co64) in layout.tracks.iter().zip(wide) {
        children.push(trak(plan, track, base, use_co64)?);
    }
    let moov = container(b"moov", &children);
    if moov.len() > MAX_MOOV_BYTES {
        return Err(Mp4Error::OutOfRange("moov size"));
    }
    Ok(moov)
}

fn mvhd(plan: &ClipPlan, duration: u64, next_track_id: u32) -> Result<Vec<u8>, Mp4Error> {
    let mut body = Be::new();
    body.u32(mp4_time(plan)).u32(mp4_time(plan));
    body.u32(MOVIE_TIMESCALE)
        .u32(to_u32(duration, "movie duration")?);
    body.u32(0x0001_0000).u16(FULL_VOLUME).zeros(10).matrix();
    body.zeros(24).u32(next_track_id);
    Ok(full_box(b"mvhd", 0, 0, &body.into_vec()))
}

fn trak(plan: &ClipPlan, track: &TrackPlan, base: u64, wide: bool) -> Result<Vec<u8>, Mp4Error> {
    Ok(container(
        b"trak",
        &[
            tkhd(plan, track)?,
            edts(&track.edits)?,
            mdia(plan, track, base, wide)?,
        ],
    ))
}

fn tkhd(plan: &ClipPlan, track: &TrackPlan) -> Result<Vec<u8>, Mp4Error> {
    let is_video = track.kind == TrackKind::Video;
    let duration = to_u32(track.presentation_duration(), "track duration")?;
    let mut body = Be::new();
    body.u32(mp4_time(plan)).u32(mp4_time(plan));
    body.u32(track.track_id).u32(0).u32(duration);
    body.zeros(8).i16(0).i16(0);
    body.u16(if is_video { 0 } else { FULL_VOLUME })
        .u16(0)
        .matrix();
    if is_video {
        body.u32(plan.video.width << 16)
            .u32(plan.video.height << 16);
    } else {
        body.u32(0).u32(0);
    }
    Ok(full_box(
        b"tkhd",
        0,
        TRACK_FLAGS_ENABLED_IN_MOVIE,
        &body.into_vec(),
    ))
}

fn edts(edits: &[Edit]) -> Result<Vec<u8>, Mp4Error> {
    let mut body = Be::new();
    body.u32(edits.len() as u32);
    for edit in edits {
        let media_time =
            i32::try_from(edit.media_time).map_err(|_| Mp4Error::OutOfRange("edit media time"))?;
        body.u32(to_u32(edit.segment_duration, "edit duration")?);
        body.i32(media_time).i16(1).i16(0);
    }
    let elst = full_box(b"elst", 0, 0, &body.into_vec());
    Ok(mp4_box(b"edts", &elst))
}

fn mdia(plan: &ClipPlan, track: &TrackPlan, base: u64, wide: bool) -> Result<Vec<u8>, Mp4Error> {
    let is_video = track.kind == TrackKind::Video;
    let entry = match track.kind {
        TrackKind::Video => avc1_entry(&plan.video)?,
        TrackKind::Audio(n) => mp4a_entry(track.track_id, &plan.audio[n])?,
    };
    let media_header = if is_video { vmhd() } else { smhd() };
    let minf = container(
        b"minf",
        &[media_header, dinf(), stbl_box(track, &entry, base, wide)?],
    );
    Ok(container(
        b"mdia",
        &[mdhd(plan, track)?, hdlr(plan, track.kind), minf],
    ))
}

fn mdhd(plan: &ClipPlan, track: &TrackPlan) -> Result<Vec<u8>, Mp4Error> {
    let mut body = Be::new();
    body.u32(mp4_time(plan)).u32(mp4_time(plan));
    body.u32(track.timescale);
    body.u32(to_u32(track.media_duration, "media duration")?);
    body.u16(LANGUAGE_UNDETERMINED).u16(0);
    Ok(full_box(b"mdhd", 0, 0, &body.into_vec()))
}

fn hdlr_name(plan: &ClipPlan, kind: TrackKind) -> String {
    match kind {
        TrackKind::Audio(n) => plan
            .audio_names
            .get(n)
            .cloned()
            .unwrap_or_else(|| track_name(kind)),
        TrackKind::Video => track_name(kind),
    }
}

fn hdlr(plan: &ClipPlan, kind: TrackKind) -> Vec<u8> {
    let handler: &[u8; 4] = if kind == TrackKind::Video {
        b"vide"
    } else {
        b"soun"
    };
    let mut body = Be::new();
    body.u32(0).bytes(handler).zeros(12);
    body.bytes(hdlr_name(plan, kind).as_bytes()).u8(0);
    full_box(b"hdlr", 0, 0, &body.into_vec())
}

fn vmhd() -> Vec<u8> {
    full_box(b"vmhd", 0, 1, &[0; 8])
}

fn smhd() -> Vec<u8> {
    full_box(b"smhd", 0, 0, &[0; 4])
}

fn dinf() -> Vec<u8> {
    let url = full_box(b"url ", 0, 1, &[]);
    let mut body = Be::new();
    body.u32(1).bytes(&url);
    mp4_box(b"dinf", &full_box(b"dref", 0, 0, &body.into_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_names_follow_the_audio_slot() {
        assert_eq!(track_name(TrackKind::Video), "Hindsight Video");
        assert_eq!(track_name(TrackKind::Audio(0)), "Desktop Audio");
        assert_eq!(track_name(TrackKind::Audio(1)), "Microphone");
        assert_eq!(track_name(TrackKind::Audio(2)), "Audio 3");
    }

    #[test]
    fn audio_names_override_the_slot_default() {
        let plan = crate::mp4::fixtures::empty_plan().with_audio_names(vec!["Microphone".into()]);
        assert_eq!(hdlr_name(&plan, TrackKind::Audio(0)), "Microphone");
        assert_eq!(hdlr_name(&plan, TrackKind::Audio(1)), "Microphone");
        assert_eq!(hdlr_name(&plan, TrackKind::Video), "Hindsight Video");
        let plain = crate::mp4::fixtures::empty_plan();
        assert_eq!(hdlr_name(&plain, TrackKind::Audio(0)), "Desktop Audio");
    }

    #[test]
    fn mp4_time_is_offset_from_1904() {
        let mut plan = crate::mp4::fixtures::empty_plan();
        plan.created_unix_secs = 0;
        assert_eq!(mp4_time(&plan), 2_082_844_800);
        plan.created_unix_secs = u64::MAX;
        assert_eq!(mp4_time(&plan), u32::MAX);
    }

    #[test]
    fn edit_list_rejects_media_times_beyond_i32() {
        let edit = Edit {
            segment_duration: 1,
            media_time: i64::from(i32::MAX) + 1,
        };
        assert!(edts(&[edit]).is_err());
    }

    #[test]
    fn edit_list_encodes_empty_edits_as_minus_one() {
        let edit = Edit {
            segment_duration: 50,
            media_time: -1,
        };
        let bytes = edts(&[edit]).unwrap();
        let entry = &bytes[bytes.len() - 12..];
        assert_eq!(&entry[..4], &50u32.to_be_bytes());
        assert_eq!(&entry[4..8], &(-1i32).to_be_bytes());
        assert_eq!(&entry[8..], &[0, 1, 0, 0]);
    }
}
