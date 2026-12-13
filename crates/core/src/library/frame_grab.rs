use std::path::Path;

use windows::Win32::Media::MediaFoundation::{
    IMFMediaBuffer, IMFSample, IMFSourceReader, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ALL_STREAMS,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_ENDOFSTREAM, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Video, MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Variant::VT_I8;
use windows::core::{GUID, PCWSTR};

use super::error::{LibraryError, LibraryResult, WinContext};
use super::win::wide_path;

pub const PREFERRED_SEEK_100NS: i64 = 10_000_000;
const SEEK_TOLERANCE_100NS: i64 = 200_000;
const MAX_DECODED_FRAMES: usize = 120;
const BYTES_PER_PIXEL: usize = 4;
const VIDEO_STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

pub fn seek_target(duration_ms: u64) -> i64 {
    let tenth = i64::try_from(duration_ms).unwrap_or(i64::MAX / 1_000) * 1_000;
    PREFERRED_SEEK_100NS.min(tenth)
}

pub fn grab_frame(path: &Path, duration_ms: u64, display: (u32, u32)) -> LibraryResult<RawFrame> {
    let reader = open_reader(path)?;
    let target = seek_target(duration_ms);
    if target > 0 {
        seek(&reader, target)?;
    }
    let sample = read_frame_near(&reader, target)?;
    let (width, height, stride) = output_geometry(&reader)?;
    let visible = visible_size((width, height), display);
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }.ctx("ConvertToContiguousBuffer")?;
    let bgra = with_locked(&buffer, |data| pack_rows(data, height, stride, visible))?;
    Ok(RawFrame {
        width: visible.0,
        height: visible.1,
        bgra,
    })
}

fn open_reader(path: &Path) -> LibraryResult<IMFSourceReader> {
    let mut attributes = None;
    unsafe { MFCreateAttributes(&mut attributes, 1) }.ctx("MFCreateAttributes")?;
    let attributes = attributes.ok_or(LibraryError::NoVideoFrame)?;
    unsafe { attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1) }
        .ctx("enable video processing")?;
    let url = wide_path(path);
    let reader = unsafe { MFCreateSourceReaderFromURL(PCWSTR(url.as_ptr()), &attributes) }
        .ctx("MFCreateSourceReaderFromURL")?;
    unsafe {
        reader
            .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
            .ctx("deselect streams")?;
        reader
            .SetStreamSelection(VIDEO_STREAM, true)
            .ctx("select video stream")?;
    }
    let media_type = unsafe { MFCreateMediaType() }.ctx("MFCreateMediaType")?;
    unsafe {
        media_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .ctx("set major type")?;
        media_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .ctx("set RGB32 subtype")?;
        reader
            .SetCurrentMediaType(VIDEO_STREAM, None, &media_type)
            .ctx("SetCurrentMediaType(RGB32)")?;
    }
    Ok(reader)
}

fn seek(reader: &IMFSourceReader, position: i64) -> LibraryResult<()> {
    let mut value = PROPVARIANT::default();
    unsafe {
        let inner = &mut *value.Anonymous.Anonymous;
        inner.vt = VT_I8;
        inner.Anonymous.hVal = position;
        reader.SetCurrentPosition(&GUID::zeroed(), &value)
    }
    .ctx("SetCurrentPosition")
}

fn read_frame_near(reader: &IMFSourceReader, target: i64) -> LibraryResult<IMFSample> {
    let mut last = None;
    for _ in 0..MAX_DECODED_FRAMES {
        let mut flags = 0u32;
        let mut timestamp = 0i64;
        let mut sample = None;
        unsafe {
            reader.ReadSample(
                VIDEO_STREAM,
                0,
                None,
                Some(&mut flags),
                Some(&mut timestamp),
                Some(&mut sample),
            )
        }
        .ctx("ReadSample")?;
        if let Some(sample) = sample {
            last = Some(sample);
            if timestamp >= target - SEEK_TOLERANCE_100NS {
                break;
            }
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            break;
        }
    }
    last.ok_or(LibraryError::NoVideoFrame)
}

fn output_geometry(reader: &IMFSourceReader) -> LibraryResult<(u32, u32, i32)> {
    let media_type =
        unsafe { reader.GetCurrentMediaType(VIDEO_STREAM) }.ctx("GetCurrentMediaType")?;
    let size = unsafe { media_type.GetUINT64(&MF_MT_FRAME_SIZE) }.ctx("read frame size")?;
    let width = (size >> 32) as u32;
    let height = (size & u64::from(u32::MAX)) as u32;
    let tight = i32::try_from(width as usize * BYTES_PER_PIXEL)
        .map_err(|_| LibraryError::FrameLayout("frame too wide"))?;
    let stride = unsafe { media_type.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.map_or(tight, |s| s as i32);
    Ok((width, height, stride))
}

fn visible_size(frame: (u32, u32), display: (u32, u32)) -> (u32, u32) {
    let pick = |coded: u32, shown: u32| if shown == 0 { coded } else { coded.min(shown) };
    (pick(frame.0, display.0), pick(frame.1, display.1))
}

fn with_locked<T>(
    buffer: &IMFMediaBuffer,
    work: impl FnOnce(&[u8]) -> LibraryResult<T>,
) -> LibraryResult<T> {
    let mut data = std::ptr::null_mut();
    let mut len = 0u32;
    unsafe { buffer.Lock(&mut data, None, Some(&mut len)) }.ctx("IMFMediaBuffer::Lock")?;
    let result = if data.is_null() {
        Err(LibraryError::FrameLayout("null buffer"))
    } else {
        work(unsafe { std::slice::from_raw_parts(data, len as usize) })
    };
    let _ = unsafe { buffer.Unlock() };
    result
}

pub fn pack_rows(
    data: &[u8],
    height: u32,
    stride: i32,
    visible: (u32, u32),
) -> LibraryResult<Vec<u8>> {
    let pitch = stride.unsigned_abs() as usize;
    let row_bytes = visible.0 as usize * BYTES_PER_PIXEL;
    let rows = height as usize;
    if visible.1 as usize > rows || row_bytes > pitch {
        return Err(LibraryError::FrameLayout("visible area exceeds the frame"));
    }
    if rows == 0 || data.len() < pitch * (rows - 1) + row_bytes {
        return Err(LibraryError::FrameLayout("buffer shorter than the frame"));
    }
    let mut out = Vec::with_capacity(row_bytes * visible.1 as usize);
    for row in 0..visible.1 as usize {
        let source = if stride < 0 { rows - 1 - row } else { row };
        let start = source * pitch;
        out.extend_from_slice(&data[start..start + row_bytes]);
    }
    for pixel in out.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
        pixel[3] = u8::MAX;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: usize, rows: usize, pitch: usize) -> Vec<u8> {
        let mut data = vec![0u8; pitch * rows];
        for row in 0..rows {
            for x in 0..width {
                data[row * pitch + x * 4] = row as u8;
                data[row * pitch + x * 4 + 1] = x as u8;
            }
        }
        data
    }

    #[test]
    fn seek_target_is_one_second_or_a_tenth() {
        assert_eq!(seek_target(60_000), PREFERRED_SEEK_100NS);
        assert_eq!(seek_target(5_000), 5_000_000);
        assert_eq!(seek_target(0), 0);
    }

    #[test]
    fn top_down_rows_are_copied_tightly_with_opaque_alpha() {
        let data = frame(3, 2, 16);
        let out = pack_rows(&data, 2, 16, (3, 2)).unwrap();
        assert_eq!(out.len(), 24);
        assert_eq!(&out[0..4], &[0, 0, 0, 255]);
        assert_eq!(&out[12..16], &[1, 0, 0, 255]);
        assert_eq!(out[20 + 1], 2);
    }

    #[test]
    fn bottom_up_rows_are_flipped_and_cropped() {
        let data = frame(4, 3, 16);
        let out = pack_rows(&data, 3, -16, (2, 2)).unwrap();
        assert_eq!(out.len(), 16);
        assert_eq!(out[0], 2);
        assert_eq!(out[8], 1);
    }

    #[test]
    fn short_or_mismatched_buffers_are_rejected() {
        let data = frame(4, 3, 16);
        assert!(pack_rows(&data[..40], 3, 16, (4, 3)).is_err());
        assert!(pack_rows(&data, 3, 16, (5, 3)).is_err());
        assert!(pack_rows(&data, 3, 16, (4, 4)).is_err());
        assert!(pack_rows(&[], 0, 16, (0, 0)).is_err());
    }

    #[test]
    fn display_size_crops_coded_padding() {
        assert_eq!(visible_size((1920, 1088), (1920, 1080)), (1920, 1080));
        assert_eq!(visible_size((1280, 720), (0, 0)), (1280, 720));
    }
}
