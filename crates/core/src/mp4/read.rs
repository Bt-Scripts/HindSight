use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::error::Mp4Error;
use super::timing::{HUNDRED_NS_PER_SECOND, rescale};
use crate::buffer::index::{AudioFormat, SampleEntry, TrackId, VideoFormat};

pub const AAC_PRIMING_SAMPLES: u32 = 1024;
const MAX_MOOV_BYTES: u64 = 256 * 1024 * 1024;
const VISUAL_ENTRY_FIELDS: usize = 78;
const AUDIO_ENTRY_FIELDS: usize = 28;
const EMPTY_EDIT: i64 = -1;
const MAX_SAMPLES: usize = 10_000_000;

#[derive(Clone, Debug)]
pub struct SourceClip {
    pub video: VideoFormat,
    pub video_samples: Vec<SampleEntry>,
    pub audio: Vec<AudioFormat>,
    pub audio_names: Vec<String>,
    pub audio_samples: Vec<Vec<SampleEntry>>,
}

struct Rd<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Rd<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8], Mp4Error> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.data.len());
        let end = end.ok_or(Mp4Error::Malformed("box ends early"))?;
        let out = &self.data[self.at..end];
        self.at = end;
        Ok(out)
    }

    fn skip(&mut self, n: usize) -> Result<(), Mp4Error> {
        self.bytes(n).map(|_| ())
    }

    fn u8(&mut self) -> Result<u8, Mp4Error> {
        Ok(self.bytes(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, Mp4Error> {
        let b = self.bytes(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, Mp4Error> {
        let b = self.bytes(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, Mp4Error> {
        Ok((u64::from(self.u32()?) << 32) | u64::from(self.u32()?))
    }

    fn rest(&self) -> &'a [u8] {
        &self.data[self.at..]
    }
}

type Atom<'a> = ([u8; 4], &'a [u8]);

fn atoms(data: &[u8]) -> Result<Vec<Atom<'_>>, Mp4Error> {
    let mut out = Vec::new();
    let mut rd = Rd::new(data);
    while rd.rest().len() >= 8 {
        let size = u64::from(rd.u32()?);
        let kind = fourcc(rd.bytes(4)?);
        let (header, total) = match size {
            1 => (16, rd.u64()?),
            0 => (8, (rd.rest().len() + 8) as u64),
            n => (8, n),
        };
        let body_len = total
            .checked_sub(header)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(Mp4Error::Malformed("box size"))?;
        out.push((kind, rd.bytes(body_len)?));
    }
    Ok(out)
}

fn fourcc(bytes: &[u8]) -> [u8; 4] {
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

fn find<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<Option<&'a [u8]>, Mp4Error> {
    Ok(atoms(data)?.into_iter().find(|(k, _)| k == kind).map(|(_, b)| b))
}

fn need<'a>(data: &'a [u8], kind: &[u8; 4], what: &'static str) -> Result<&'a [u8], Mp4Error> {
    find(data, kind)?.ok_or(Mp4Error::Malformed(what))
}

pub fn read_clip(path: &Path) -> Result<SourceClip, Mp4Error> {
    let moov = read_moov(path)?;
    parse_moov(&moov)
}

fn read_moov(path: &Path) -> Result<Vec<u8>, Mp4Error> {
    let io = || Mp4Error::io(path);
    let mut file = File::open(path).map_err(io())?;
    let len = file.seek(SeekFrom::End(0)).map_err(io())?;
    let mut at = 0u64;
    while at + 8 <= len {
        file.seek(SeekFrom::Start(at)).map_err(io())?;
        let mut head = [0u8; 16];
        file.read_exact(&mut head[..8]).map_err(io())?;
        let size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        let (header, total) = match size {
            1 => {
                file.read_exact(&mut head[8..]).map_err(io())?;
                let mut wide = [0u8; 8];
                wide.copy_from_slice(&head[8..]);
                (16, u64::from_be_bytes(wide))
            }
            0 => (8, len - at),
            n => (8, n),
        };
        let end = at
            .checked_add(total)
            .filter(|&end| total >= header && end <= len)
            .ok_or(Mp4Error::Malformed("top-level box size"))?;
        if &head[4..8] == b"moov" {
            let body = total - header;
            if body > MAX_MOOV_BYTES {
                return Err(Mp4Error::Malformed("moov is too large"));
            }
            let mut data = vec![0u8; body as usize];
            file.read_exact(&mut data).map_err(io())?;
            return Ok(data);
        }
        at = end;
    }
    Err(Mp4Error::Malformed("no moov box"))
}

enum Track {
    Video(VideoFormat, Vec<SampleEntry>),
    Audio(AudioFormat, String, Vec<SampleEntry>),
}

fn parse_moov(moov: &[u8]) -> Result<SourceClip, Mp4Error> {
    let movie_timescale = header_timescale(need(moov, b"mvhd", "no mvhd")?)?;
    let mut video = None;
    let mut audio = Vec::new();
    let mut audio_names = Vec::new();
    let mut audio_samples = Vec::new();
    for (kind, trak) in atoms(moov)? {
        if &kind != b"trak" {
            continue;
        }
        match parse_trak(trak, movie_timescale, audio.len())? {
            Some(Track::Video(..)) if video.is_some() => {
                return Err(Mp4Error::Unsupported("more than one video track"));
            }
            Some(Track::Video(format, samples)) => video = Some((format, samples)),
            Some(Track::Audio(format, name, samples)) => {
                audio.push(format);
                audio_names.push(name);
                audio_samples.push(samples);
            }
            None => {}
        }
    }
    let (video, video_samples) = video.ok_or(Mp4Error::Unsupported("clips without video"))?;
    if video_samples.is_empty() {
        return Err(Mp4Error::EmptySelection);
    }
    Ok(SourceClip { video, video_samples, audio, audio_names, audio_samples })
}

fn header_timescale(body: &[u8]) -> Result<u32, Mp4Error> {
    let mut rd = Rd::new(body);
    let version = rd.u8()?;
    rd.skip(if version == 1 { 3 + 16 } else { 3 + 8 })?;
    match rd.u32()? {
        0 => Err(Mp4Error::Malformed("zero timescale")),
        scale => Ok(scale),
    }
}

struct Timeline {
    timescale: u32,
    empty_100ns: i64,
    media_time: i64,
}

impl Timeline {
    fn to_100ns(&self, ticks: i64) -> i64 {
        rescale(ticks, self.timescale, HUNDRED_NS_PER_SECOND)
    }

    fn present(&self, tick: i64) -> i64 {
        self.empty_100ns + self.to_100ns(tick - self.media_time)
    }
}

fn parse_trak(trak: &[u8], movie_timescale: u32, audio_index: usize) -> Result<Option<Track>, Mp4Error> {
    let mdia = need(trak, b"mdia", "no mdia")?;
    let (handler, name) = parse_hdlr(need(mdia, b"hdlr", "no hdlr")?)?;
    if &handler != b"vide" && &handler != b"soun" {
        return Ok(None);
    }
    let timescale = header_timescale(need(mdia, b"mdhd", "no mdhd")?)?;
    let elst = match find(trak, b"edts")? {
        Some(edts) => find(edts, b"elst")?,
        None => None,
    };
    let (empty_100ns, media_time) = match elst {
        Some(body) => parse_elst(body, movie_timescale)?,
        None => (0, 0),
    };
    let timeline = Timeline { timescale, empty_100ns, media_time };
    let stbl = need(need(mdia, b"minf", "no minf")?, b"stbl", "no stbl")?;
    if find(stbl, b"ctts")?.is_some() {
        return Err(Mp4Error::Unsupported("clips with B-frames"));
    }
    let entry = sample_entry(need(stbl, b"stsd", "no stsd")?)?;
    if &handler == b"vide" {
        let format = parse_avc1(entry)?;
        let samples = expand(stbl, TrackId::Video, &timeline, 0)?;
        return Ok(Some(Track::Video(format, samples)));
    }
    let format = parse_mp4a(entry, timescale)?;
    let slot = u8::try_from(audio_index).map_err(|_| Mp4Error::Unsupported("that many audio tracks"))?;
    let priming = timeline.to_100ns(i64::from(AAC_PRIMING_SAMPLES));
    let samples = expand(stbl, TrackId::Audio(slot), &timeline, priming)?;
    Ok(Some(Track::Audio(format, name, samples)))
}

fn parse_hdlr(body: &[u8]) -> Result<([u8; 4], String), Mp4Error> {
    let mut rd = Rd::new(body);
    rd.skip(8)?;
    let handler = fourcc(rd.bytes(4)?);
    rd.skip(12)?;
    let name = String::from_utf8_lossy(rd.rest()).trim_end_matches('\0').to_string();
    Ok((handler, name))
}

fn parse_elst(body: &[u8], movie_timescale: u32) -> Result<(i64, i64), Mp4Error> {
    let mut rd = Rd::new(body);
    let version = rd.u8()?;
    rd.skip(3)?;
    let mut empty = 0i64;
    for _ in 0..rd.u32()? {
        let (segment, media_time) = if version == 1 {
            (rd.u64()? as i64, rd.u64()? as i64)
        } else {
            (i64::from(rd.u32()?), i64::from(rd.u32()? as i32))
        };
        rd.skip(4)?;
        if media_time != EMPTY_EDIT {
            return Ok((empty, media_time));
        }
        empty += rescale(segment, movie_timescale, HUNDRED_NS_PER_SECOND);
    }
    Ok((empty, 0))
}

fn sample_entry(stsd: &[u8]) -> Result<Atom<'_>, Mp4Error> {
    let entries = atoms(stsd.get(8..).ok_or(Mp4Error::Malformed("stsd"))?)?;
    entries.into_iter().next().ok_or(Mp4Error::Malformed("empty stsd"))
}

fn parameter_sets<'a>(rd: &mut Rd<'a>, count: u8) -> Result<Option<Vec<u8>>, Mp4Error> {
    let mut first = None;
    for _ in 0..count {
        let len = usize::from(rd.u16()?);
        let nal = rd.bytes(len)?;
        first.get_or_insert_with(|| nal.to_vec());
    }
    Ok(first)
}

fn parse_avc1((kind, body): Atom<'_>) -> Result<VideoFormat, Mp4Error> {
    if &kind != b"avc1" {
        return Err(Mp4Error::Unsupported("video that is not H.264"));
    }
    let mut rd = Rd::new(body);
    rd.skip(24)?;
    let width = u32::from(rd.u16()?);
    let height = u32::from(rd.u16()?);
    let children = body.get(VISUAL_ENTRY_FIELDS..).ok_or(Mp4Error::Malformed("avc1"))?;
    let mut rd = Rd::new(need(children, b"avcC", "no avcC")?);
    rd.skip(5)?;
    let sps_count = rd.u8()? & 0x1F;
    let sps = parameter_sets(&mut rd, sps_count)?;
    let pps_count = rd.u8()?;
    let pps = parameter_sets(&mut rd, pps_count)?;
    Ok(VideoFormat {
        width,
        height,
        sps: sps.ok_or(Mp4Error::InvalidSps("missing"))?,
        pps: pps.ok_or(Mp4Error::InvalidPps("missing"))?,
    })
}

fn parse_mp4a((kind, body): Atom<'_>, sample_rate: u32) -> Result<AudioFormat, Mp4Error> {
    if &kind != b"mp4a" {
        return Err(Mp4Error::Unsupported("audio that is not AAC"));
    }
    let mut rd = Rd::new(body);
    rd.skip(16)?;
    let channels = rd.u16()?;
    let children = body.get(AUDIO_ENTRY_FIELDS..).ok_or(Mp4Error::Malformed("mp4a"))?;
    let esds = need(children, b"esds", "no esds")?;
    let config = parse_esds(esds.get(4..).ok_or(Mp4Error::Malformed("esds"))?)?;
    Ok(AudioFormat {
        sample_rate,
        channels,
        audio_specific_config: config,
        priming_samples: AAC_PRIMING_SAMPLES,
    })
}

fn descriptor(rd: &mut Rd) -> Result<(u8, usize), Mp4Error> {
    let tag = rd.u8()?;
    let mut len = 0usize;
    for _ in 0..4 {
        let byte = rd.u8()?;
        len = (len << 7) | usize::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            break;
        }
    }
    Ok((tag, len))
}

fn parse_esds(body: &[u8]) -> Result<Vec<u8>, Mp4Error> {
    let bad = || Mp4Error::InvalidAudioConfig("unexpected esds layout");
    let mut rd = Rd::new(body);
    if descriptor(&mut rd)?.0 != 0x03 {
        return Err(bad());
    }
    rd.skip(2)?;
    let flags = rd.u8()?;
    if flags & 0x80 != 0 {
        rd.skip(2)?;
    }
    if flags & 0x40 != 0 {
        let len = usize::from(rd.u8()?);
        rd.skip(len)?;
    }
    if flags & 0x20 != 0 {
        rd.skip(2)?;
    }
    if descriptor(&mut rd)?.0 != 0x04 {
        return Err(bad());
    }
    rd.skip(13)?;
    let (tag, len) = descriptor(&mut rd)?;
    if tag != 0x05 {
        return Err(bad());
    }
    Ok(rd.bytes(len)?.to_vec())
}

fn entries(body: &[u8], header: usize) -> Result<Vec<u32>, Mp4Error> {
    let mut rd = Rd::new(body);
    rd.skip(header)?;
    let mut out = Vec::with_capacity(rd.rest().len() / 4);
    while rd.rest().len() >= 4 {
        out.push(rd.u32()?);
    }
    Ok(out)
}

fn sizes(stbl: &[u8]) -> Result<Vec<u32>, Mp4Error> {
    let mut rd = Rd::new(need(stbl, b"stsz", "no stsz")?);
    rd.skip(4)?;
    let fixed = rd.u32()?;
    let count = rd.u32()? as usize;
    if count > MAX_SAMPLES {
        return Err(Mp4Error::Malformed("too many samples"));
    }
    if fixed != 0 {
        return Ok(vec![fixed; count]);
    }
    (0..count).map(|_| rd.u32()).collect()
}

fn chunk_offsets(stbl: &[u8]) -> Result<Vec<u64>, Mp4Error> {
    if let Some(body) = find(stbl, b"co64")? {
        let mut rd = Rd::new(body);
        rd.skip(4)?;
        let count = rd.u32()?;
        return (0..count).map(|_| rd.u64()).collect();
    }
    let stco = need(stbl, b"stco", "no stco")?;
    Ok(entries(stco, 8)?.into_iter().map(u64::from).collect())
}

fn expand(stbl: &[u8], track: TrackId, timeline: &Timeline, lead: i64) -> Result<Vec<SampleEntry>, Mp4Error> {
    let sizes = sizes(stbl)?;
    let offsets = chunk_offsets(stbl)?;
    let stts = entries(need(stbl, b"stts", "no stts")?, 8)?;
    let stts = stts.as_chunks::<2>().0;
    let total = stts.iter().try_fold(0usize, |sum, &[count, _]| sum.checked_add(count as usize));
    if total != Some(sizes.len()) {
        return Err(Mp4Error::Malformed("sample tables disagree"));
    }
    let deltas: Vec<u32> =
        stts.iter().flat_map(|&[count, delta]| std::iter::repeat_n(delta, count as usize)).collect();
    let runs: Vec<(u32, u32)> = entries(need(stbl, b"stsc", "no stsc")?, 8)?
        .as_chunks::<3>()
        .0
        .iter()
        .map(|&[first, per_chunk, _]| (first, per_chunk))
        .collect();
    let keyframes: Option<HashSet<u32>> = match find(stbl, b"stss")? {
        Some(body) => Some(entries(body, 8)?.into_iter().collect()),
        None => None,
    };
    let mut samples = Vec::with_capacity(sizes.len());
    let mut tick = 0i64;
    for (chunk_index, &chunk_offset) in offsets.iter().enumerate() {
        let number = chunk_index as u32 + 1;
        let per_chunk = runs.iter().take_while(|(first, _)| *first <= number).last().map_or(0, |r| r.1);
        let mut offset = chunk_offset;
        for _ in 0..per_chunk {
            let n = samples.len();
            let (Some(&size), Some(&delta)) = (sizes.get(n), deltas.get(n)) else {
                return Err(Mp4Error::Malformed("sample tables disagree"));
            };
            samples.push(SampleEntry {
                track,
                offset,
                size,
                pts: timeline.present(tick) + lead,
                duration: u32::try_from(timeline.to_100ns(i64::from(delta))).unwrap_or(u32::MAX),
                keyframe: keyframes.as_ref().is_none_or(|k| k.contains(&(n as u32 + 1))),
            });
            offset += u64::from(size);
            tick += i64::from(delta);
        }
    }
    if samples.len() != sizes.len() {
        return Err(Mp4Error::Malformed("sample tables disagree"));
    }
    Ok(samples)
}
