use std::error::Error;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

type Res<T> = Result<T, Box<dyn Error>>;

pub struct Mp4Probe {
    pub duration: f64,
    pub video: usize,
    pub audio: usize,
    pub names: Vec<String>,
    pub faststart: bool,
}

pub fn probe_mp4(path: &Path) -> Res<Mp4Probe> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut offset = 0;
    let mut moov = None;
    let mut faststart = false;
    while offset + 8 <= len {
        file.seek(SeekFrom::Start(offset))?;
        let mut header = [0u8; 16];
        file.read_exact(&mut header[..8])?;
        let mut size = u64::from(be32(&header[0..4]));
        let kind = [header[4], header[5], header[6], header[7]];
        let mut body = 8;
        if size == 1 {
            file.read_exact(&mut header[8..16])?;
            size = u64::from_be_bytes(header[8..16].try_into()?);
            body = 16;
        } else if size == 0 {
            size = len - offset;
        }
        if &kind == b"moov" {
            let mut bytes = vec![0u8; (size - body) as usize];
            file.read_exact(&mut bytes)?;
            moov = Some(bytes);
        } else if &kind == b"mdat" {
            faststart = moov.is_some();
        }
        offset += size.max(8);
    }
    let moov = moov.ok_or("no moov box")?;
    let mut probe = Mp4Probe {
        duration: movie_duration(&moov).ok_or("no mvhd")?,
        video: 0,
        audio: 0,
        names: Vec::new(),
        faststart,
    };
    for trak in children(&moov).filter(|(k, _)| k == b"trak") {
        let hdlr = children(trak.1)
            .find(|(k, _)| k == b"mdia")
            .and_then(|(_, mdia)| children(mdia).find(|(k, _)| k == b"hdlr"))
            .ok_or("trak without hdlr")?
            .1;
        match &hdlr[8..12] {
            b"vide" => probe.video += 1,
            b"soun" => probe.audio += 1,
            _ => {}
        }
        let name = hdlr.get(24..).unwrap_or_default();
        probe.names.push(
            String::from_utf8_lossy(name)
                .trim_end_matches('\0')
                .to_string(),
        );
    }
    Ok(probe)
}

fn movie_duration(moov: &[u8]) -> Option<f64> {
    let (_, mvhd) = children(moov).find(|(k, _)| k == b"mvhd")?;
    let (scale, duration) = if mvhd.first()? == &1 {
        (
            be32(mvhd.get(20..24)?),
            u64::from_be_bytes(mvhd.get(24..32)?.try_into().ok()?),
        )
    } else {
        (be32(mvhd.get(12..16)?), u64::from(be32(mvhd.get(16..20)?)))
    };
    Some(duration as f64 / f64::from(scale.max(1)))
}

fn children(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let size = be32(rest.get(0..4)?) as usize;
        let kind: [u8; 4] = rest.get(4..8)?.try_into().ok()?;
        let body = rest.get(8..size)?;
        rest = &rest[size.max(8)..];
        Some((kind, body))
    })
}

fn be32(bytes: &[u8]) -> u32 {
    bytes
        .get(0..4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_be_bytes)
}
