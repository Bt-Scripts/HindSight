use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use super::error::{LibraryError, LibraryResult};

pub const MAX_MOOV_BYTES: u64 = 64 * 1024 * 1024;
const SMALL_HEADER: u64 = 8;
const LARGE_HEADER: u64 = 16;
const MS_PER_SECOND: u128 = 1_000;
const PROBE_BUFFER_BYTES: usize = 4 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackInfo {
    pub handler: [u8; 4],
    pub timescale: u32,
    pub duration: u64,
    pub width: u32,
    pub height: u32,
}

impl TrackInfo {
    pub fn is_video(&self) -> bool {
        &self.handler == b"vide"
    }

    pub fn is_audio(&self) -> bool {
        &self.handler == b"soun"
    }

    fn duration_ms(&self) -> u64 {
        ticks_to_ms(self.duration, self.timescale)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mp4Info {
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub tracks: Vec<TrackInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BoxHeader {
    kind: [u8; 4],
    header: u64,
    total: u64,
}

pub fn probe_file(path: &Path) -> LibraryResult<Mp4Info> {
    let file = File::open(path).map_err(LibraryError::io(path))?;
    let mut reader = BufReader::with_capacity(PROBE_BUFFER_BYTES, file);
    probe_reader(&mut reader).map_err(|error| match error {
        LibraryError::Io { source, .. } => LibraryError::Io {
            path: path.to_path_buf(),
            source,
        },
        other => other,
    })
}

pub fn probe_reader<R: Read + Seek>(reader: &mut R) -> LibraryResult<Mp4Info> {
    let moov = read_moov(reader)?;
    parse_moov(&moov)
}

fn io_error(source: std::io::Error) -> LibraryError {
    LibraryError::Io {
        path: Default::default(),
        source,
    }
}

fn read_moov<R: Read + Seek>(reader: &mut R) -> LibraryResult<Vec<u8>> {
    let len = reader.seek(SeekFrom::End(0)).map_err(io_error)?;
    let mut at = 0u64;
    while at.saturating_add(SMALL_HEADER) <= len {
        reader.seek(SeekFrom::Start(at)).map_err(io_error)?;
        let header = read_header(reader, len - at)?;
        if &header.kind == b"moov" {
            return read_payload(reader, &header);
        }
        at = at.saturating_add(header.total);
    }
    Err(LibraryError::Probe("no moov box"))
}

fn read_header<R: Read>(reader: &mut R, remaining: u64) -> LibraryResult<BoxHeader> {
    let mut small = [0u8; 8];
    reader.read_exact(&mut small).map_err(io_error)?;
    let size = u64::from(u32::from_be_bytes([small[0], small[1], small[2], small[3]]));
    let kind = [small[4], small[5], small[6], small[7]];
    let (header, total) = match size {
        0 => (SMALL_HEADER, remaining),
        1 => {
            let mut large = [0u8; 8];
            reader.read_exact(&mut large).map_err(io_error)?;
            (LARGE_HEADER, u64::from_be_bytes(large))
        }
        n => (SMALL_HEADER, n),
    };
    if total < header {
        return Err(LibraryError::Probe("box smaller than its header"));
    }
    Ok(BoxHeader {
        kind,
        header,
        total,
    })
}

fn read_payload<R: Read>(reader: &mut R, header: &BoxHeader) -> LibraryResult<Vec<u8>> {
    let len = header.total - header.header;
    if len > MAX_MOOV_BYTES {
        return Err(LibraryError::Probe("moov box is too large"));
    }
    let mut payload = Vec::new();
    reader
        .take(len)
        .read_to_end(&mut payload)
        .map_err(io_error)?;
    if payload.len() as u64 != len {
        return Err(LibraryError::Probe("moov box is truncated"));
    }
    Ok(payload)
}

fn children(data: &[u8]) -> LibraryResult<Vec<([u8; 4], &[u8])>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        let rest = &data[at..];
        let size = be32(rest, 0)? as usize;
        let kind = fourcc(rest, 4)?;
        let (header, total) = match size {
            0 => (8, rest.len()),
            1 => (16, usize::try_from(be64(rest, 8)?).unwrap_or(usize::MAX)),
            n => (8, n),
        };
        if total < header || total > rest.len() {
            return Err(LibraryError::Probe("child box overruns its parent"));
        }
        out.push((kind, &rest[header..total]));
        at += total;
    }
    Ok(out)
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> LibraryResult<Option<&'a [u8]>> {
    Ok(children(data)?
        .into_iter()
        .find(|(k, _)| k == kind)
        .map(|(_, body)| body))
}

fn require<'a>(data: &'a [u8], kind: &[u8; 4], missing: &'static str) -> LibraryResult<&'a [u8]> {
    child(data, kind)?.ok_or(LibraryError::Probe(missing))
}

fn parse_moov(moov: &[u8]) -> LibraryResult<Mp4Info> {
    let (timescale, duration) = parse_timing(require(moov, b"mvhd", "missing mvhd")?)?;
    let tracks = children(moov)?
        .into_iter()
        .filter(|(kind, _)| kind == b"trak")
        .map(|(_, body)| parse_track(body))
        .collect::<LibraryResult<Vec<_>>>()?;
    let video = tracks.iter().find(|t| t.is_video());
    let movie_ms = known(duration).map_or(0, |d| ticks_to_ms(d, timescale));
    let duration_ms = if movie_ms > 0 {
        movie_ms
    } else {
        tracks.iter().map(TrackInfo::duration_ms).max().unwrap_or(0)
    };
    Ok(Mp4Info {
        duration_ms,
        width: video.map_or(0, |t| t.width),
        height: video.map_or(0, |t| t.height),
        tracks,
    })
}

fn parse_track(trak: &[u8]) -> LibraryResult<TrackInfo> {
    let (width, height) = parse_dimensions(require(trak, b"tkhd", "missing tkhd")?)?;
    let mdia = require(trak, b"mdia", "missing mdia")?;
    let (timescale, duration) = parse_timing(require(mdia, b"mdhd", "missing mdhd")?)?;
    let handler = match child(mdia, b"hdlr")? {
        Some(hdlr) => fourcc(hdlr, 8)?,
        None => *b"    ",
    };
    Ok(TrackInfo {
        handler,
        timescale,
        duration: known(duration).unwrap_or(0),
        width,
        height,
    })
}

fn parse_timing(full_box: &[u8]) -> LibraryResult<(u32, u64)> {
    match full_box.first() {
        Some(1) => Ok((be32(full_box, 20)?, be64(full_box, 24)?)),
        Some(0) => Ok((be32(full_box, 12)?, u64::from(be32(full_box, 16)?))),
        _ => Err(LibraryError::Probe("unsupported header version")),
    }
}

fn parse_dimensions(tkhd: &[u8]) -> LibraryResult<(u32, u32)> {
    let at = match tkhd.first() {
        Some(1) => 88,
        Some(0) => 76,
        _ => return Err(LibraryError::Probe("unsupported tkhd version")),
    };
    Ok((be32(tkhd, at)? >> 16, be32(tkhd, at + 4)? >> 16))
}

fn known(duration: u64) -> Option<u64> {
    (duration != u64::MAX && duration != u64::from(u32::MAX)).then_some(duration)
}

fn ticks_to_ms(ticks: u64, timescale: u32) -> u64 {
    if timescale == 0 {
        return 0;
    }
    let ms = u128::from(ticks) * MS_PER_SECOND / u128::from(timescale);
    u64::try_from(ms).unwrap_or(u64::MAX)
}

fn bytes<const N: usize>(data: &[u8], at: usize) -> LibraryResult<[u8; N]> {
    data.get(at..at.saturating_add(N))
        .and_then(|slice| <[u8; N]>::try_from(slice).ok())
        .ok_or(LibraryError::Probe("box is truncated"))
}

fn be32(data: &[u8], at: usize) -> LibraryResult<u32> {
    bytes::<4>(data, at).map(u32::from_be_bytes)
}

fn be64(data: &[u8], at: usize) -> LibraryResult<u64> {
    bytes::<8>(data, at).map(u64::from_be_bytes)
}

fn fourcc(data: &[u8], at: usize) -> LibraryResult<[u8; 4]> {
    bytes::<4>(data, at)
}

#[cfg(test)]
pub(crate) fn top_level_boxes(data: &[u8]) -> Vec<([u8; 4], std::ops::Range<usize>)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        let mut cursor = std::io::Cursor::new(&data[at..]);
        let header = read_header(&mut cursor, (data.len() - at) as u64).unwrap();
        let end = at + header.total as usize;
        out.push((header.kind, at..end));
        at = end;
    }
    out
}
