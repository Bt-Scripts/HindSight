use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Media::MediaFoundation::{
    IMFMediaBuffer, IMFSourceReader, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ANY_STREAM, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_ERROR, MFAudioFormat_Float, MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio,
};
use windows::core::PCWSTR;

use super::error::{LibraryError, LibraryResult, WinContext};
use super::levels::{LevelMap, PeakAccumulator, SLOT_MS, TrackLevels};
use super::win::{ComScope, wide_path};
use crate::audio::MfRuntime;
use crate::mp4::read::read_clip;

const MAX_STREAMS: u32 = 16;
const MAX_EMPTY_READS: u32 = 10_000;
const FLOAT_BYTES: usize = 4;

pub fn decode_levels(path: &Path, cancel: &AtomicBool) -> LibraryResult<LevelMap> {
    let _com = ComScope::multi_threaded();
    let _runtime = MfRuntime::acquire()?;
    let names = read_clip(path).map(|clip| clip.audio_names).unwrap_or_default();
    let reader = open_reader(path)?;
    let streams = audio_streams(&reader);
    let mut accumulators = streams
        .iter()
        .map(|&stream| configure(&reader, stream))
        .collect::<LibraryResult<Vec<_>>>()?;
    if !streams.is_empty() {
        read_all(&reader, &streams, &mut accumulators, cancel)?;
    }
    let tracks = accumulators
        .into_iter()
        .enumerate()
        .map(|(index, acc)| TrackLevels {
            name: names.get(index).cloned().unwrap_or_else(|| format!("Track {}", index + 1)),
            peaks: acc.finish(),
        })
        .collect();
    Ok(LevelMap { slot_ms: SLOT_MS, tracks })
}

fn open_reader(path: &Path) -> LibraryResult<IMFSourceReader> {
    let url = wide_path(path);
    let reader = unsafe { MFCreateSourceReaderFromURL(PCWSTR(url.as_ptr()), None) }.ctx("MFCreateSourceReaderFromURL")?;
    unsafe { reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false) }.ctx("deselect streams")?;
    Ok(reader)
}

fn audio_streams(reader: &IMFSourceReader) -> Vec<u32> {
    let mut streams = Vec::new();
    for index in 0..MAX_STREAMS {
        let Ok(native) = (unsafe { reader.GetNativeMediaType(index, 0) }) else {
            break;
        };
        if unsafe { native.GetGUID(&MF_MT_MAJOR_TYPE) }.is_ok_and(|major| major == MFMediaType_Audio) {
            streams.push(index);
        }
    }
    streams
}

fn configure(reader: &IMFSourceReader, stream: u32) -> LibraryResult<PeakAccumulator> {
    let wanted = unsafe { MFCreateMediaType() }.ctx("MFCreateMediaType")?;
    unsafe {
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ctx("set audio major type")?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float).ctx("set float subtype")?;
        reader.SetStreamSelection(stream, true).ctx("select audio stream")?;
        reader.SetCurrentMediaType(stream, None, &wanted).ctx("SetCurrentMediaType(float)")?;
    }
    let current = unsafe { reader.GetCurrentMediaType(stream) }.ctx("GetCurrentMediaType")?;
    let rate = unsafe { current.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }.ctx("read sample rate")?;
    let channels = unsafe { current.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.ctx("read channel count")?;
    Ok(PeakAccumulator::new(rate, u16::try_from(channels).unwrap_or(2), SLOT_MS))
}

fn read_all(
    reader: &IMFSourceReader,
    streams: &[u32],
    accumulators: &mut [PeakAccumulator],
    cancel: &AtomicBool,
) -> LibraryResult<()> {
    let mut done = vec![false; streams.len()];
    let mut empty_reads = 0u32;
    while done.iter().any(|d| !d) {
        if cancel.load(Ordering::Relaxed) {
            return Err(LibraryError::Aborted);
        }
        let mut actual = 0u32;
        let mut flags = 0u32;
        let mut sample = None;
        unsafe {
            reader.ReadSample(
                MF_SOURCE_READER_ANY_STREAM.0 as u32,
                0,
                Some(&mut actual),
                Some(&mut flags),
                None,
                Some(&mut sample),
            )
        }
        .ctx("ReadSample")?;
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            return Err(LibraryError::Probe("the audio could not be decoded"));
        }
        let slot = streams.iter().position(|&s| s == actual);
        match (sample, slot) {
            (Some(sample), Some(slot)) => {
                empty_reads = 0;
                let buffer = unsafe { sample.ConvertToContiguousBuffer() }.ctx("ConvertToContiguousBuffer")?;
                with_floats(&buffer, |floats| accumulators[slot].push(floats))?;
            }
            _ => {
                empty_reads += 1;
                if empty_reads > MAX_EMPTY_READS {
                    return Err(LibraryError::Probe("the audio stopped without an end"));
                }
            }
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            match slot {
                Some(slot) => done[slot] = true,
                None => done.iter_mut().for_each(|d| *d = true),
            }
        }
    }
    Ok(())
}

fn with_floats(buffer: &IMFMediaBuffer, work: impl FnOnce(&[f32])) -> LibraryResult<()> {
    let mut data = std::ptr::null_mut();
    let mut len = 0u32;
    unsafe { buffer.Lock(&mut data, None, Some(&mut len)) }.ctx("IMFMediaBuffer::Lock")?;
    if !data.is_null() {
        let bytes = unsafe { std::slice::from_raw_parts(data, len as usize) };
        let floats: Vec<f32> = bytes
            .chunks_exact(FLOAT_BYTES)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        work(&floats);
    }
    let _ = unsafe { buffer.Unlock() };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a real clip: set HINDSIGHT_TEST_CLIP"]
    fn decodes_a_real_clip() {
        let path = std::env::var("HINDSIGHT_TEST_CLIP").expect("HINDSIGHT_TEST_CLIP");
        let map = decode_levels(Path::new(&path), &AtomicBool::new(false)).expect("decode");
        for track in &map.tracks {
            let loudest = track.peaks.iter().map(|p| p[0].max(p[1])).max().unwrap_or(0);
            println!("{}: {} slots, loudest level {loudest}", track.name, track.peaks.len());
        }
        assert!(!map.tracks.is_empty());
        assert!(map.tracks.iter().all(|t| !t.peaks.is_empty()));
        assert!(map.tracks.iter().any(|t| t.peaks.iter().any(|p| p[0] > 0)));
    }
}
