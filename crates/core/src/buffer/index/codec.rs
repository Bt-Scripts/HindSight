use thiserror::Error;

use super::crc32::crc32;
use super::{AudioFormat, ChunkIndex, SampleEntry, TrackId, VideoFormat};

const MAGIC: [u8; 4] = *b"HSIX";
const VERSION: u16 = 1;
const HEADER_LEN: usize = 10;
const CRC_LEN: usize = 4;
const SAMPLE_LEN: usize = 26;
pub const MAX_AUDIO_TRACKS: usize = 2;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum IndexError {
    #[error("index data is truncated")]
    Truncated,
    #[error("index data has an unknown magic")]
    BadMagic,
    #[error("index version {0} is not supported")]
    UnsupportedVersion(u16),
    #[error("index checksum mismatch")]
    BadChecksum,
    #[error("index data is invalid: {0}")]
    Invalid(&'static str),
    #[error("index field {0} is too large to encode")]
    TooLarge(&'static str),
}

impl ChunkIndex {
    pub fn encode(&self) -> Result<Vec<u8>, IndexError> {
        if self.audio.len() > MAX_AUDIO_TRACKS {
            return Err(IndexError::TooLarge("audio tracks"));
        }
        let mut body = Vec::with_capacity(256 + self.samples.len() * SAMPLE_LEN);
        put_header_fields(&mut body, self);
        put_video(&mut body, &self.video)?;
        body.push(self.audio.len() as u8);
        for format in &self.audio {
            put_audio(&mut body, format)?;
        }
        put_samples(&mut body, &self.samples)?;
        let body_len = u32::try_from(body.len()).map_err(|_| IndexError::TooLarge("body"))?;
        let mut out = Vec::with_capacity(HEADER_LEN + body.len() + CRC_LEN);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&body_len.to_le_bytes());
        out.extend_from_slice(&body);
        let checksum = crc32(&out);
        out.extend_from_slice(&checksum.to_le_bytes());
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<ChunkIndex, IndexError> {
        let body = verified_body(bytes)?;
        let mut reader = Reader::new(body);
        let index = read_index(&mut reader)?;
        if reader.remaining() != 0 {
            return Err(IndexError::Invalid("trailing bytes in body"));
        }
        Ok(index)
    }
}

fn verified_body(bytes: &[u8]) -> Result<&[u8], IndexError> {
    if bytes.len() < HEADER_LEN {
        return Err(IndexError::Truncated);
    }
    if bytes[..4] != MAGIC {
        return Err(IndexError::BadMagic);
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != VERSION {
        return Err(IndexError::UnsupportedVersion(version));
    }
    let body_len = u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]) as usize;
    let total = HEADER_LEN
        .checked_add(body_len)
        .and_then(|n| n.checked_add(CRC_LEN))
        .ok_or(IndexError::Truncated)?;
    if bytes.len() < total {
        return Err(IndexError::Truncated);
    }
    if bytes.len() > total {
        return Err(IndexError::Invalid("trailing bytes after checksum"));
    }
    let (covered, tail) = bytes.split_at(total - CRC_LEN);
    let stored = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
    if crc32(covered) != stored {
        return Err(IndexError::BadChecksum);
    }
    Ok(&covered[HEADER_LEN..])
}

fn put_header_fields(out: &mut Vec<u8>, index: &ChunkIndex) {
    out.extend_from_slice(&index.epoch.to_le_bytes());
    out.extend_from_slice(&index.seq.to_le_bytes());
    out.extend_from_slice(&index.start_pts.to_le_bytes());
    out.extend_from_slice(&index.end_pts.to_le_bytes());
}

fn put_blob(out: &mut Vec<u8>, blob: &[u8], what: &'static str) -> Result<(), IndexError> {
    let len = u16::try_from(blob.len()).map_err(|_| IndexError::TooLarge(what))?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(blob);
    Ok(())
}

fn put_video(out: &mut Vec<u8>, video: &VideoFormat) -> Result<(), IndexError> {
    out.extend_from_slice(&video.width.to_le_bytes());
    out.extend_from_slice(&video.height.to_le_bytes());
    put_blob(out, &video.sps, "sps")?;
    put_blob(out, &video.pps, "pps")
}

fn put_audio(out: &mut Vec<u8>, audio: &AudioFormat) -> Result<(), IndexError> {
    out.extend_from_slice(&audio.sample_rate.to_le_bytes());
    out.extend_from_slice(&audio.channels.to_le_bytes());
    out.extend_from_slice(&audio.priming_samples.to_le_bytes());
    put_blob(out, &audio.audio_specific_config, "audio specific config")
}

fn put_samples(out: &mut Vec<u8>, samples: &[SampleEntry]) -> Result<(), IndexError> {
    let count = u32::try_from(samples.len()).map_err(|_| IndexError::TooLarge("samples"))?;
    out.extend_from_slice(&count.to_le_bytes());
    for sample in samples {
        out.push(sample.track.code());
        out.extend_from_slice(&sample.offset.to_le_bytes());
        out.extend_from_slice(&sample.size.to_le_bytes());
        out.extend_from_slice(&sample.pts.to_le_bytes());
        out.extend_from_slice(&sample.duration.to_le_bytes());
        out.push(u8::from(sample.keyframe));
    }
    Ok(())
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Reader { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], IndexError> {
        let end = self.pos.checked_add(n).ok_or(IndexError::Truncated)?;
        let slice = self.data.get(self.pos..end).ok_or(IndexError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], IndexError> {
        self.take(N)?.try_into().map_err(|_| IndexError::Truncated)
    }

    fn u8(&mut self) -> Result<u8, IndexError> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, IndexError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, IndexError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, IndexError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn i64(&mut self) -> Result<i64, IndexError> {
        Ok(i64::from_le_bytes(self.array()?))
    }

    fn blob(&mut self) -> Result<Vec<u8>, IndexError> {
        let len = usize::from(self.u16()?);
        Ok(self.take(len)?.to_vec())
    }
}

fn read_index(reader: &mut Reader) -> Result<ChunkIndex, IndexError> {
    let epoch = reader.u32()?;
    let seq = reader.u64()?;
    let start_pts = reader.i64()?;
    let end_pts = reader.i64()?;
    if end_pts < start_pts {
        return Err(IndexError::Invalid("end before start"));
    }
    let video = read_video(reader)?;
    let audio = read_audio_formats(reader)?;
    let samples = read_samples(reader, audio.len())?;
    Ok(ChunkIndex {
        epoch,
        seq,
        start_pts,
        end_pts,
        video,
        audio,
        samples,
    })
}

fn read_video(reader: &mut Reader) -> Result<VideoFormat, IndexError> {
    Ok(VideoFormat {
        width: reader.u32()?,
        height: reader.u32()?,
        sps: reader.blob()?,
        pps: reader.blob()?,
    })
}

fn read_audio_formats(reader: &mut Reader) -> Result<Vec<AudioFormat>, IndexError> {
    let count = usize::from(reader.u8()?);
    if count > MAX_AUDIO_TRACKS {
        return Err(IndexError::Invalid("too many audio tracks"));
    }
    (0..count)
        .map(|_| {
            Ok(AudioFormat {
                sample_rate: reader.u32()?,
                channels: reader.u16()?,
                priming_samples: reader.u32()?,
                audio_specific_config: reader.blob()?,
            })
        })
        .collect()
}

fn read_samples(reader: &mut Reader, audio_tracks: usize) -> Result<Vec<SampleEntry>, IndexError> {
    let count = reader.u32()? as usize;
    let needed = count.checked_mul(SAMPLE_LEN).ok_or(IndexError::Truncated)?;
    if needed > reader.remaining() {
        return Err(IndexError::Truncated);
    }
    (0..count)
        .map(|_| read_sample(reader, audio_tracks))
        .collect()
}

fn read_sample(reader: &mut Reader, audio_tracks: usize) -> Result<SampleEntry, IndexError> {
    let track = TrackId::from_code(reader.u8()?);
    if let TrackId::Audio(n) = track
        && usize::from(n) >= audio_tracks
    {
        return Err(IndexError::Invalid("sample references a missing track"));
    }
    let offset = reader.u64()?;
    let size = reader.u32()?;
    let pts = reader.i64()?;
    let duration = reader.u32()?;
    let keyframe = match reader.u8()? {
        0 => false,
        1 => true,
        _ => return Err(IndexError::Invalid("keyframe flag")),
    };
    Ok(SampleEntry {
        track,
        offset,
        size,
        pts,
        duration,
        keyframe,
    })
}

#[cfg(test)]
mod tests;
